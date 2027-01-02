//! Durable event access. Participant profiles use the shared encrypted indexed
//! repository; the explicit standalone constructor preserves legacy SDK files.
//! Owned reads distinguish absence from storage errors and retain no body cache.
use super::repository::EventRepository;
use super::repository::maintenance::{MaintenanceState, ProfileStart};
use super::repository::pages::PageBudget;
use super::sync::SyncStore;
use super::{AppendOutcome, Author, ConversationId, Event, EventId, LogError};
use crate::storage::profile::context::ProfileStorage;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

pub(crate) mod legacy;

enum Backend {
    Legacy(Box<legacy::LegacyEventLog>),
    Indexed(Box<EventRepository>),
}

pub struct PersistentEventLog {
    backend: Backend,
    #[cfg(test)]
    fail_sync: bool,
    #[cfg(test)]
    read_failure: bool,
    #[cfg(test)]
    read_failure_id: Option<EventId>,
}

pub(crate) struct CausalParents {
    pub(crate) events: HashMap<EventId, Event>,
    pub(crate) heads: Vec<EventId>,
}

/// A saved causal cut can include a long single-parent chain. Discover the
/// next key from the verified body inside the page, not just from the roots.
/// This is still a collecting caller. No bodies or permissions survive it.
pub(super) struct ParentWalk {
    conversation: ConversationId,
    excluded: HashSet<EventId>,
    pending: Vec<EventId>,
    scheduled: HashSet<EventId>,
    heads: HashSet<EventId>,
    events: HashMap<EventId, Event>,
}

impl ParentWalk {
    pub(super) fn read_page(
        &mut self,
        mut get: impl FnMut(&EventId) -> Result<Option<Event>, LogError>,
    ) -> Result<(), LogError> {
        // Stop after the body that crosses the variable-size threshold.
        // One legal body may be larger, as for an exact point read.
        let mut bytes = 0usize;
        for _ in 0..16 {
            let Some(id) = self.pending.pop() else { break };
            let event =
                get(&id)?.ok_or_else(|| LogError::CorruptFile("causal parent missing".into()))?;
            if event.conversation_id != self.conversation || self.excluded.contains(&id) {
                return Err(LogError::CorruptFile("invalid causal parent".into()));
            }
            bytes = bytes
                .saturating_add(event.ciphertext.len())
                .saturating_add(std::mem::size_of_val(event.parents.as_slice()));
            for parent in &event.parents {
                self.heads.remove(parent);
                if self.scheduled.insert(*parent) {
                    self.pending.push(*parent);
                }
            }
            self.events.insert(id, event);
            if bytes >= 256 * 1024 {
                break;
            }
        }
        Ok(())
    }
}

impl PersistentEventLog {
    /// Reconstruct exactly the supplied roots and their ancestors. Only a
    /// root can be a head, and a root referenced by any parent is not one.
    pub(crate) fn collect_causal_parents(
        &self,
        conversation: ConversationId,
        roots: &[EventId],
        effects: &[Event],
    ) -> Result<CausalParents, LogError> {
        let mut scheduled = HashSet::new();
        let pending = roots
            .iter()
            .copied()
            .filter(|id| scheduled.insert(*id))
            .collect();
        let mut walk = ParentWalk {
            conversation,
            excluded: effects.iter().map(|event| event.id).collect(),
            pending,
            heads: scheduled.clone(),
            scheduled,
            events: HashMap::new(),
        };
        while !walk.pending.is_empty() {
            match &self.backend {
                Backend::Legacy(_) => walk.read_page(|id| self.get(id))?,
                Backend::Indexed(repository) => repository.read_parent_page(
                    &mut walk,
                    #[cfg(test)]
                    |id| self.check_read(Some(id)),
                )?,
            }
        }
        let mut heads: Vec<_> = walk.heads.into_iter().collect();
        heads.sort();
        Ok(CausalParents {
            events: walk.events,
            heads,
        })
    }

    /// Standalone compatibility owner. A retired participant source contains a
    /// distinct magic and therefore cannot be opened by this legacy writer.
    pub fn open(path: &Path, password: &str) -> Result<Self, LogError> {
        Ok(Self::from_backend(Backend::Legacy(Box::new(
            legacy::LegacyEventLog::open(path, password)?,
        ))))
    }
    pub(crate) fn open_profile(
        profile: Arc<ProfileStorage>,
        password: &str,
    ) -> Result<Self, LogError> {
        let repository = profile.participant_events(password)?;
        repository.initialize_selections()?;
        Ok(Self::from_backend(Backend::Indexed(Box::new(repository))))
    }
    fn from_backend(backend: Backend) -> Self {
        Self {
            backend,
            #[cfg(test)]
            fail_sync: false,
            #[cfg(test)]
            read_failure: false,
            #[cfg(test)]
            read_failure_id: None,
        }
    }
    pub(crate) fn repository(&self) -> Result<&EventRepository, LogError> {
        match &self.backend {
            Backend::Indexed(repository) => Ok(repository),
            Backend::Legacy(_) => Err(LogError::AdmissionRejected(
                "indexed profile required".into(),
            )),
        }
    }
    /// Indexed readers combining event metadata with other participant facts
    /// must pass through the same per-event read check as event_conversation.
    pub(crate) fn repository_for_read(&self, id: &EventId) -> Result<&EventRepository, LogError> {
        self.check_read(Some(id))?;
        self.repository()
    }

    fn check_read(&self, _id: Option<&EventId>) -> Result<(), LogError> {
        #[cfg(test)]
        if self.read_failure
            || self
                .read_failure_id
                .as_ref()
                .is_some_and(|id| Some(id) == _id)
        {
            return Err(LogError::Io(std::io::Error::other(
                "injected event read failure",
            )));
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn fail_reads(&mut self, fail: bool) {
        self.read_failure = fail;
    }
    #[cfg(test)]
    pub(crate) fn fail_read_for(&mut self, id: Option<EventId>) {
        self.read_failure_id = id;
    }
    #[cfg(test)]
    pub(crate) fn before_rewrite_rename(&mut self, hook: Box<dyn FnOnce() + Send + Sync>) {
        match &mut self.backend {
            Backend::Legacy(log) => log.before_rewrite_rename(hook),
            Backend::Indexed(repository) => repository.before_mutation(hook),
        }
    }
    pub fn append(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
        self.append_with_precommit(event, || Ok(()))
    }
    pub(crate) fn append_with_precommit(
        &mut self,
        event: Event,
        precommit: impl FnOnce() -> Result<(), LogError>,
    ) -> Result<AppendOutcome, LogError> {
        match &mut self.backend {
            Backend::Legacy(log) => log.append_with_precommit(event, precommit),
            Backend::Indexed(repository) => repository.append_with_precommit(&event, precommit),
        }
    }
    #[cfg(test)]
    pub(crate) fn fail_sync_for_test(&mut self, enabled: bool) {
        self.fail_sync = enabled;
    }
    pub fn sync(&self) -> Result<(), LogError> {
        #[cfg(test)]
        if self.fail_sync {
            return Err(std::io::Error::other("injected event-log sync failure").into());
        }
        match &self.backend {
            Backend::Legacy(log) => log.sync(),
            Backend::Indexed(repository) => repository.sync(),
        }
    }
    pub(crate) fn retained_profile_publication(
        &self,
        key: &[u8; 32],
    ) -> Result<Option<Event>, LogError> {
        self.profile_publication_id(key)?
            .map(|id| self.get(&id))
            .transpose()
            .map(Option::flatten)
    }

    pub(crate) fn profile_publication_id(
        &self,
        key: &[u8; 32],
    ) -> Result<Option<EventId>, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(_) => Ok(None),
            Backend::Indexed(repository) => repository.profile_publication_id(key),
        }
    }
    pub(crate) fn append_profile_publication(
        &mut self,
        event: Event,
        key: &[u8; 32],
    ) -> Result<AppendOutcome, LogError> {
        match &mut self.backend {
            Backend::Legacy(log) => log.append(event),
            Backend::Indexed(repository) => repository.append_profile_publication(&event, key),
        }
    }

    pub(crate) fn append_file_chunk(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
        match &mut self.backend {
            Backend::Indexed(repo) => repo.append_file_chunk(&event),
            Backend::Legacy(log) => log.append_durable(event),
        }
    }
    pub fn append_durable(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
        match &mut self.backend {
            Backend::Legacy(log) => log.append_durable(event),
            Backend::Indexed(repository) => repository.append(&event),
        }
    }
    pub(crate) fn append_durable_observed(
        &mut self,
        event: Event,
        observe: impl FnOnce(
            &rusqlite::Connection,
            super::repository::EventDomainId,
            &Event,
        ) -> Result<(), LogError>,
    ) -> Result<AppendOutcome, LogError> {
        match &mut self.backend {
            // Standalone legacy logs have no local SQL observation owner.
            Backend::Legacy(log) => log.append_durable(event),
            Backend::Indexed(repository) => repository.append_observed(&event, observe),
        }
    }
    pub(crate) fn append_channel_batch_atomic(&mut self, events: &[Event]) -> Result<(), LogError> {
        match &mut self.backend {
            Backend::Legacy(log) => log.append_channel_batch_atomic(events),
            Backend::Indexed(repository) => repository.append_channel_batch_atomic(events),
        }
    }
    pub(crate) fn append_channel_batch_observed(
        &mut self,
        events: &[Event],
        observe: impl FnMut(
            &rusqlite::Connection,
            super::repository::EventDomainId,
            &Event,
        ) -> Result<(), LogError>,
    ) -> Result<(), LogError> {
        match &mut self.backend {
            Backend::Legacy(log) => log.append_channel_batch_atomic(events),
            Backend::Indexed(repository) => {
                repository.append_channel_batch_observed(events, observe)
            }
        }
    }
    pub fn has(&self, id: &EventId) -> Result<bool, LogError> {
        self.check_read(Some(id))?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.has(id)),
            Backend::Indexed(repository) => repository.has(id),
        }
    }
    pub(crate) fn retained_prefix_len(
        &self,
        ids: &[EventId],
        scope_hint: &mut Option<ConversationId>,
    ) -> Result<usize, LogError> {
        for id in ids {
            self.check_read(Some(id))?;
        }
        match &self.backend {
            Backend::Legacy(log) => Ok(ids.iter().take_while(|id| log.has(id)).count()),
            Backend::Indexed(repository) => repository.retained_prefix_len(ids, scope_hint),
        }
    }

    #[track_caller]
    pub(crate) fn event_conversation(
        &self,
        id: &EventId,
    ) -> Result<Option<ConversationId>, LogError> {
        self.check_read(Some(id))?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.get(id)?.map(|event| event.conversation_id)),
            Backend::Indexed(repository) => repository.event_conversation(id),
        }
    }
    /// Keep missing IDs and repeated holders in their original positions.
    #[track_caller]
    pub(crate) fn event_conversation_page(
        &self,
        ids: &[EventId],
    ) -> Result<Vec<Option<ConversationId>>, LogError> {
        if ids.len() > 32 {
            return Err(LogError::AdmissionRejected(
                "event scope page exceeds 32".into(),
            ));
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        match &self.backend {
            Backend::Legacy(_) => ids.iter().map(|id| self.event_conversation(id)).collect(),
            Backend::Indexed(repository) => {
                for id in ids {
                    self.check_read(Some(id))?;
                }
                repository.event_conversation_page(ids)
            }
        }
    }

    /// Collect only a bounded page before locking the connection. Advancing
    /// the caller's iterator under the database guard could reenter storage.
    #[track_caller]
    pub(crate) fn all_in_conversation(
        &self,
        group: ConversationId,
        ids: impl IntoIterator<Item = EventId>,
    ) -> Result<bool, LogError> {
        let Backend::Indexed(repository) = &self.backend else {
            for id in ids {
                if self.event_conversation(&id)? != Some(group) {
                    return Ok(false);
                }
            }
            return Ok(true);
        };
        let mut ids = ids.into_iter();
        while let Some(first) = ids.next() {
            let mut page = [first; 32];
            let mut len = 1;
            for id in ids.by_ref().take(page.len() - 1) {
                page[len] = id;
                len += 1;
            }
            if !repository.page_in_conversation(
                group,
                &page[..len],
                #[cfg(test)]
                |id| self.check_read(Some(id)),
            )? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    #[track_caller]
    pub fn get(&self, id: &EventId) -> Result<Option<Event>, LogError> {
        self.check_read(Some(id))?;
        match &self.backend {
            Backend::Legacy(log) => log.get(id),
            Backend::Indexed(repository) => repository.get(id),
        }
    }
    pub(crate) fn get_verified_retained(
        &self,
        id: &EventId,
    ) -> Result<Option<super::repository::VerifiedRetainedEvent>, LogError> {
        self.check_read(Some(id))?;
        self.repository()?.get_verified(id)
    }

    pub(crate) fn get_bounded(
        &self,
        id: &EventId,
        bytes: usize,
    ) -> Result<Option<Event>, LogError> {
        self.check_read(Some(id))?;
        self.repository()?.get_bounded(id, bytes)
    }
    pub(crate) fn count_kind(
        &self,
        conversation: &ConversationId,
        kind: super::EventKind,
    ) -> Result<u64, LogError> {
        self.check_read(None)?;
        self.repository()?.count_kind(conversation, kind)
    }
    pub(crate) fn headers_page(
        &self,
        conversation: &ConversationId,
        cursor: Option<&super::repository::pages::PageCursor>,
        budget: PageBudget,
    ) -> Result<super::repository::pages::Page<super::repository::EventHeader>, LogError> {
        self.check_read(None)?;
        self.repository()?
            .headers_page(conversation, cursor, budget)
    }
    pub fn authored_event(
        &self,
        conversation: ConversationId,
        author: Author,
        seq: u64,
    ) -> Result<Option<Event>, LogError> {
        self.check_read(None)?;
        let event = match &self.backend {
            Backend::Legacy(log) => log.authored_event(conversation, author, seq),
            Backend::Indexed(repository) => repository.authored_event(&conversation, &author, seq),
        }?;
        self.check_read(event.as_ref().map(|event| &event.id))?;
        Ok(event)
    }
    pub(crate) fn count_and_last_id(
        &self,
        conversation: &ConversationId,
    ) -> Result<(u64, Option<EventId>), LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => {
                let events = log.events(conversation);
                Ok((events.len() as u64, events.last().map(|event| event.id)))
            }
            Backend::Indexed(repository) => repository.count_and_last_id(conversation),
        }
    }
    /// Explicit collecting compatibility read. Channel replay still uses this
    /// temporary owned collection; ordinary exact reads and network export page.
    pub fn events(&self, conversation: &ConversationId) -> Result<Vec<Event>, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.events(conversation).into_iter().cloned().collect()),
            Backend::Indexed(repository) => repository.collect_events(conversation),
        }
    }
    /// The projection discards each fetched body before the next page is read.
    /// Retained projection metadata remains an explicit collecting consumer.
    pub(crate) fn project_events<T>(
        &self,
        conversation: &ConversationId,
        mut project: impl FnMut(Event) -> T,
    ) -> Result<Vec<T>, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log
                .events(conversation)
                .into_iter()
                .map(|event| project(event.clone()))
                .collect()),
            Backend::Indexed(repository) => repository.project_events(conversation, project),
        }
    }
    pub fn conversations(&self) -> Result<Vec<ConversationId>, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.conversations()),
            Backend::Indexed(repository) => repository.collect_conversations(),
        }
    }
    pub fn all_event_ids(&self) -> Result<Vec<EventId>, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.all_event_ids()),
            Backend::Indexed(repository) => repository.collect_ids(),
        }
    }
    pub fn message_keys_after(
        &self,
        conversation: ConversationId,
        author: Author,
        cursor: Option<(u64, EventId)>,
        limit: usize,
    ) -> Result<Vec<(u64, EventId)>, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.message_keys_after(conversation, author, cursor, limit)),
            Backend::Indexed(repository) => {
                repository.message_keys_after(conversation, author, cursor, limit)
            }
        }
    }
    pub fn heads(&self, conversation: &ConversationId) -> Result<Vec<EventId>, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.heads(conversation)),
            Backend::Indexed(repository) => repository.heads(conversation),
        }
    }
    pub fn version_vector(
        &self,
        conversation: &ConversationId,
    ) -> Result<HashMap<Author, u64>, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.version_vector(conversation)),
            Backend::Indexed(repository) => repository.collect_author_maxima(conversation),
        }
    }
    pub fn prepare(&self, conversation: &ConversationId) -> Result<(Vec<EventId>, u64), LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => log.prepare(conversation),
            Backend::Indexed(repository) => repository.prepare(conversation),
        }
    }
    pub fn next_sequence(
        &self,
        conversation: &ConversationId,
        author: &Author,
    ) -> Result<u64, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => log.next_sequence(conversation, author),
            Backend::Indexed(repository) => repository.next_sequence(conversation, author),
        }
    }
    pub fn conversation_len(&self, conversation: &ConversationId) -> Result<usize, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.conversation_len(conversation)),
            Backend::Indexed(repository) => usize::try_from(repository.count(conversation)?)
                .map_err(|_| LogError::RepositoryCounterExhausted),
        }
    }
    pub fn requires_channel_v2(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.requires_channel_v2(conversation)),
            Backend::Indexed(repository) => Ok(repository
                .metadata(conversation)?
                .is_some_and(|m| m.channel_v2)),
        }
    }
    pub fn requires_channel_v3(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.requires_channel_v3(conversation)),
            Backend::Indexed(repository) => Ok(repository
                .metadata(conversation)?
                .is_some_and(|m| m.channel_v3)),
        }
    }
    pub fn requires_channel_v5(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.requires_channel_v5(conversation)),
            Backend::Indexed(repository) => {
                repository.has_kind(conversation, super::EventKind::ChannelMetadata)
            }
        }
    }
    pub fn requires_channel_v4(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.requires_channel_v4(conversation)),
            Backend::Indexed(repository) => Ok(repository
                .metadata(conversation)?
                .is_some_and(|m| m.channel_v4)),
        }
    }
    pub fn fingerprint_and_len(
        &self,
        conversation: &ConversationId,
    ) -> Result<([u8; 32], usize), LogError> {
        self.check_read(None)?;
        match &self.backend {
            Backend::Legacy(log) => Ok(log.fingerprint_and_len(conversation)),
            Backend::Indexed(repository) => {
                let (hash, count) = repository.fingerprint_and_len(conversation)?;
                Ok((
                    hash,
                    usize::try_from(count).map_err(|_| LogError::RepositoryCounterExhausted)?,
                ))
            }
        }
    }
    pub fn request_profile_compaction(
        &mut self,
        conversation: ConversationId,
    ) -> Result<(), LogError> {
        match &mut self.backend {
            Backend::Legacy(log) => {
                log.request_profile_compaction(conversation);
                Ok(())
            }
            Backend::Indexed(repository) => repository.request_profile_maintenance(&conversation),
        }
    }
    pub fn drain_one_profile_compaction(&mut self) -> Result<Option<usize>, LogError> {
        self.drain_profile_compaction_turn(false)
            .map(|(dropped, _)| dropped)
    }

    /// A checkpoint-only commit must schedule its own continuation. Removing
    /// stale candidates can leave even the old completed job's cursor unchanged.
    pub(crate) fn drain_profile_compaction_turn(
        &mut self,
        background: bool,
    ) -> Result<(Option<usize>, bool), LogError> {
        match &mut self.backend {
            Backend::Legacy(log) => log.drain_one_profile_compaction().map(|n| (n, false)),
            Backend::Indexed(repository) => {
                // The participant's mailbox shares this connection. Commit a
                // small cursor step and let the maintenance owner re-admit
                // unfinished work after releasing the log and database locks.
                let scan = PageBudget {
                    rows: 32,
                    ..PageBudget::default()
                };
                let token = if background {
                    match repository.begin_profile_turn()? {
                        ProfileStart::Quiet => return Ok((Some(0), false)),
                        ProfileStart::Checkpoint(token) => {
                            if repository.checkpoint_profile_scan(token, scan)? {
                                return Ok((None, true));
                            }
                            token
                        }
                        ProfileStart::Full(token) => token,
                    }
                } else {
                    repository.begin_profile_maintenance()?
                };
                let page = repository.step_profile_maintenance(token, scan)?;
                if page.state != MaintenanceState::Ready {
                    return Ok((
                        None,
                        page.state == MaintenanceState::Pending && page.examined > 0,
                    ));
                }
                let applied = repository.apply_profile_maintenance(token)?;
                Ok((
                    (applied.state == MaintenanceState::Ready).then_some(applied.dropped),
                    false,
                ))
            }
        }
    }
    pub fn compact_superseded_profiles(
        &mut self,
        conversation: &ConversationId,
    ) -> Result<usize, LogError> {
        match &mut self.backend {
            Backend::Legacy(log) => log.compact_superseded_profiles(conversation),
            Backend::Indexed(repository) => {
                repository.request_profile_maintenance(conversation)?;
                let mut token = repository.begin_profile_maintenance()?;
                loop {
                    let progress =
                        repository.step_profile_maintenance(token, PageBudget::default())?;
                    match progress.state {
                        MaintenanceState::Pending => continue,
                        // Charged migration advanced the source inside our step.
                        // Zero-work staleness still aborts under external churn.
                        MaintenanceState::Stale if progress.examined > 0 => {
                            token = repository.begin_profile_maintenance()?;
                        }
                        _ => break,
                    }
                }
                Ok(repository.apply_profile_maintenance(token)?.dropped)
            }
        }
    }
    /// A small transfer fits in a single cleanup transaction. Large transfers
    /// use the durable retirement owner, including inline chunks from old profiles.
    pub(crate) fn start_file_cleanup(&mut self, file: ConversationId) -> Result<bool, LogError> {
        if let Backend::Indexed(repo) = &self.backend {
            if repo.count(&file)? > 64 {
                return repo.retire_attachment(file);
            }
            repo.drop_small_attachment(file)?;
        } else {
            self.drop_conversation(&file)?;
        }
        Ok(false)
    }
    pub fn drop_conversation(&mut self, conversation: &ConversationId) -> Result<usize, LogError> {
        match &mut self.backend {
            Backend::Legacy(log) => log.drop_conversation(conversation),
            Backend::Indexed(repository) => repository.drop_conversation(conversation),
        }
    }
    pub fn retain_conversations(
        &mut self,
        keep: &HashSet<ConversationId>,
    ) -> Result<usize, LogError> {
        match &mut self.backend {
            Backend::Legacy(log) => log.retain_conversations(keep),
            Backend::Indexed(repository) => repository.retain_conversations(keep),
        }
    }
}

impl SyncStore for PersistentEventLog {
    fn requires_channel_v5(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.requires_channel_v5(conversation)
    }
    fn requires_channel_v2(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.requires_channel_v2(conversation)
    }
    fn requires_channel_v3(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.requires_channel_v3(conversation)
    }
    fn requires_channel_v4(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.requires_channel_v4(conversation)
    }
    fn fingerprint_and_len(
        &self,
        conversation: &ConversationId,
    ) -> Result<([u8; 32], usize), LogError> {
        self.fingerprint_and_len(conversation)
    }
    fn event_ids(&self, conversation: &ConversationId) -> Result<Vec<EventId>, LogError> {
        Ok(self
            .events(conversation)?
            .into_iter()
            .map(|e| e.id)
            .collect())
    }
    fn events_excluding(
        &self,
        conversation: &ConversationId,
        have: &HashSet<EventId>,
    ) -> Result<Vec<Event>, LogError> {
        let events = self.events(conversation)?;
        Ok(super::sync::causal_events(events.iter().collect())
            .into_iter()
            .filter(|event| !have.contains(&event.id))
            .cloned()
            .collect())
    }
    fn events_excluding_bounded(
        &self,
        conversation: &ConversationId,
        have: &HashSet<EventId>,
        event_budget: usize,
        max_frames: usize,
    ) -> Result<Vec<Event>, LogError> {
        let events = self.events(conversation)?;
        Ok(super::sync::bounded_events(
            super::sync::causal_events(events.iter().collect())
                .into_iter()
                .filter(|event| !have.contains(&event.id)),
            event_budget,
            max_frames,
        ))
    }
    fn ingest(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
        self.append(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventlog::{EventKind, repository::EventDomainId};
    use crate::identity::device::DeviceIdentity;
    use crate::storage::database::EncryptedDatabase;

    #[test]
    fn causal_parents_page_a_chain_and_reject_stale_or_incomplete_views() {
        use crate::storage::database::observations::READ_GUARDS;

        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(
            EncryptedDatabase::open(&dir.path().join("profile.db"), "password", b"profile")
                .unwrap(),
        );
        let domain = EventDomainId([1; 16]);
        let writer = EventRepository::new(db.clone(), domain).unwrap();
        let mut log = PersistentEventLog::from_backend(Backend::Indexed(Box::new(
            EventRepository::new(db.clone(), domain).unwrap(),
        )));
        let author = DeviceIdentity::generate();
        let group = ConversationId::new([1; 32]);
        let other = ConversationId::new([2; 32]);
        let mut ids = Vec::new();
        for n in 1..=33 {
            let event = Event::new(
                &author,
                group,
                n,
                ids.last().copied().into_iter().collect(),
                n,
                n,
                EventKind::Message,
                vec![42; 128],
            );
            writer.append(&event).unwrap();
            ids.push(event.id);
        }
        let commits = db.successful_write_commits();
        let guards = READ_GUARDS.get();
        let before = log.repository().unwrap().body_read_counts();
        let scopes = log.repository().unwrap().scope_query_count();
        let view = log
            .collect_causal_parents(group, &[ids[0], ids[32], ids[32]], &[])
            .unwrap();
        assert_eq!(view.events.len(), 33);
        assert_eq!(view.heads, [ids[32]]);
        assert_eq!(
            log.repository().unwrap().body_read_counts(),
            (before.0 + 33, before.1 + 33)
        );
        assert_eq!(READ_GUARDS.get() - guards, 3);
        assert_eq!(log.repository().unwrap().scope_query_count() - scopes, 3);
        assert_eq!(db.successful_write_commits(), commits);

        let guards = READ_GUARDS.get();
        assert!(
            log.collect_causal_parents(group, &[], &[])
                .unwrap()
                .events
                .is_empty()
        );
        assert_eq!(READ_GUARDS.get(), guards);
        log.fail_read_for(Some(ids[12]));
        assert!(matches!(
            log.collect_causal_parents(group, &[ids[32]], &[]),
            Err(LogError::Io(_))
        ));
        log.fail_read_for(None);
        let excluded = log.get(&ids[2]).unwrap().unwrap();
        assert!(
            log.collect_causal_parents(group, &[ids[3]], &[excluded])
                .is_err()
        );
        assert!(
            log.collect_causal_parents(group, &[EventId::new([95; 32])], &[])
                .is_err()
        );
        assert!(log.collect_causal_parents(other, &[ids[1]], &[]).is_err());
        assert_eq!(
            log.collect_causal_parents(group, &[ids[4]], &[])
                .unwrap()
                .events
                .len(),
            5
        );
        writer.begin_retirement(&group).unwrap();
        assert!(matches!(
            log.collect_causal_parents(group, &[ids[32]], &[]),
            Err(LogError::ConversationRetiring)
        ));
    }

    #[test]
    fn causal_parents_end_a_large_page_and_check_a_retiring_foreign_root() {
        use crate::storage::database::observations::READ_GUARDS;

        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(
            EncryptedDatabase::open(&dir.path().join("profile.db"), "password", b"profile")
                .unwrap(),
        );
        let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        let author = DeviceIdentity::generate();
        let group = ConversationId::new([1; 32]);
        let other = ConversationId::new([2; 32]);
        let first = Event::new(
            &author,
            group,
            1,
            vec![],
            1,
            1,
            EventKind::Message,
            vec![42; 128],
        );
        let large = Event::new(
            &author,
            group,
            2,
            vec![first.id],
            2,
            2,
            EventKind::Message,
            vec![42; 256 * 1024],
        );
        let foreign = Event::new(
            &author,
            other,
            1,
            vec![],
            1,
            1,
            EventKind::Message,
            vec![42; 128],
        );
        for event in [&first, &large, &foreign] {
            repo.append(event).unwrap();
        }
        let log = PersistentEventLog::from_backend(Backend::Indexed(Box::new(repo)));
        let guards = READ_GUARDS.get();
        let cut = log.collect_causal_parents(group, &[large.id], &[]).unwrap();
        assert_eq!(READ_GUARDS.get() - guards, 2);
        assert_eq!(cut.events[&large.id], large);
        assert_eq!(cut.events[&first.id], first);
        log.repository().unwrap().begin_retirement(&other).unwrap();
        // LIFO visits the active root first. Its scope cannot cover the next one.
        assert!(matches!(
            log.collect_causal_parents(group, &[foreign.id, first.id], &[]),
            Err(LogError::ConversationRetiring)
        ));
    }

    #[test]
    fn background_profile_compaction_releases_the_database_and_resumes_after_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("profile.db");
        let open = || {
            let db = Arc::new(EncryptedDatabase::open(&path, "password", b"profile").unwrap());
            EventRepository::new(db, EventDomainId([1; 16])).unwrap()
        };
        let repository = open();
        let author = DeviceIdentity::generate();
        let conversation = ConversationId::new([1; 32]);
        for sequence in 1..=40 {
            repository
                .append(&Event::new(
                    &author,
                    conversation,
                    sequence,
                    vec![],
                    sequence,
                    sequence,
                    EventKind::Profile,
                    vec![42; 128],
                ))
                .unwrap();
        }
        repository
            .request_profile_maintenance(&conversation)
            .unwrap();
        let mut log = PersistentEventLog::from_backend(Backend::Indexed(Box::new(repository)));
        assert_eq!(log.drain_one_profile_compaction().unwrap(), None);
        assert_eq!(log.conversation_len(&conversation).unwrap(), 40);
        drop(log);

        let mut reopened = PersistentEventLog::from_backend(Backend::Indexed(Box::new(open())));
        // The background owner resumes within a guarded page and gets an
        // explicit continuation even when the last run is shorter than 32.
        assert_eq!(
            reopened.drain_profile_compaction_turn(true).unwrap(),
            (None, true)
        );
        assert_eq!(reopened.conversation_len(&conversation).unwrap(), 40);
        assert_eq!(reopened.drain_one_profile_compaction().unwrap(), Some(38));
        assert_eq!(reopened.conversation_len(&conversation).unwrap(), 2);
    }

    #[test]
    fn public_profile_compaction_finishes_multiple_legacy_request_migrations() {
        let directory = tempfile::tempdir().unwrap();
        let database = Arc::new(
            EncryptedDatabase::open(&directory.path().join("profile.db"), "password", b"profile")
                .unwrap(),
        );
        let domain = EventDomainId([1; 16]);
        let repository = EventRepository::new(database.clone(), domain).unwrap();
        let author = DeviceIdentity::generate();
        let conversations = [1, 2, 3].map(|n| ConversationId::new([n; 32]));
        let mut latest = Vec::new();
        for conversation in conversations {
            for sequence in 1..=12 {
                let event = Event::new(
                    &author,
                    conversation,
                    sequence,
                    vec![],
                    sequence,
                    sequence,
                    EventKind::Profile,
                    vec![42; 128],
                );
                repository.append(&event).unwrap();
                if sequence >= 11 {
                    latest.push(event.id);
                }
            }
            // Exact old-binary request shape: no eligibility sidecar exists yet.
            database
                .transaction(|c| {
                    c.execute(
                        "INSERT INTO event_profile_requests VALUES(?1,?2)",
                        rusqlite::params![domain.0.as_slice(), conversation.as_bytes().as_slice()],
                    )?;
                    Ok(())
                })
                .unwrap();
        }
        let mut log = PersistentEventLog::from_backend(Backend::Indexed(Box::new(repository)));
        assert_eq!(
            log.compact_superseded_profiles(&conversations[0]).unwrap(),
            30
        );
        for conversation in conversations {
            assert_eq!(log.conversation_len(&conversation).unwrap(), 2);
        }
        for id in latest {
            assert!(log.has(&id).unwrap());
        }
    }
}
