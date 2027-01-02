//! Owner-published group metadata. Each publication has an independent content key;
//! current accepted holders can release only the current field to new members.
//! These are durable group controls, independent of ordinary message retention.
use super::{Node, NodeError, channel::SealedPayload};
use crate::{
    channel::{GroupKey, open_channel_message, seal_channel_message},
    eventlog::{ConversationId, Event, EventId, EventKind, LogError},
    identity::device::PublicIdentity,
};
use base64::Engine;
use bincode::Options;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

mod indexed;
pub(in crate::node) use indexed::{initialize as initialize_indexed, retire_index_on};

const MAX_CONTROL: usize = 60 * 1024;
const MAX_COVER: usize = 32 * 1024;
const MAX_ANNOUNCEMENT: usize = 4096;
const MAX_RECIPIENTS: usize = 128;
const MAX_HISTORY: usize = 20;

/// An already accepted publication. A disconnected participant can drop
/// this first delivery attempt without discarding the signed change.
#[must_use = "flush on the originating participant, or drop when offline"]
pub struct ChannelMetadataDispatch {
    node: std::sync::Arc<Node>,
    channel: ConversationId,
    recipients: Option<Vec<PublicIdentity>>,
}

impl ChannelMetadataDispatch {
    pub async fn flush(self) {
        if let Some(members) = self.recipients {
            self.node.distribute_channel(self.channel, &members).await;
        }
    }
}

#[derive(Default)]
pub(super) struct MetadataCache {
    values: std::collections::VecDeque<CachedMetadata>,
    reconciled: std::collections::VecDeque<(ConversationId, indexed::Stamp)>,
    after_channel: Option<ConversationId>,
    recovery_resweep: bool,
    recovery_after: Option<ConversationId>,
    recovery_upper: Option<ConversationId>,
    recovery_active: bool,
    recovery_complete: bool,
    preparations: indexed::PreparationCache,
}
struct CachedMetadata {
    channel: ConversationId,
    source: indexed::Stamp,
    account: String,
    identity: PublicIdentity,
    value: ChannelMetadata,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ChannelMetadata {
    /// Selected history or authority is still being indexed; no partial values are exposed.
    pub query_pending: bool,
    pub cover: Option<ChannelMetadataValue>,
    /// A validated current publication exists, but this device still needs its content key.
    pub cover_pending: bool,
    pub announcement: Option<ChannelMetadataValue>,
    pub announcement_pending: bool,
    pub announcement_history: Vec<ChannelMetadataValue>,
    pub recall_revision: Option<String>,
    pub unlimited_recall: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChannelMetadataValue {
    pub revision: String,
    pub content: Option<String>,
    pub author: String,
    pub authored_at: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Field {
    Cover,
    Announcement,
}
#[derive(Serialize, Deserialize)]
enum Control {
    Publish {
        field: Field,
        keys: SealedPayload,
        ciphertext: Vec<u8>,
    },
    Release {
        publication: EventId,
        recipient: PublicIdentity,
        sealed_key: Vec<u8>,
    },
    // Owner policy, like group history admission. No message content or member list.
    RecallMode {
        enabled: bool,
    },
}
fn encode(control: &Control) -> Result<Vec<u8>, NodeError> {
    let mut bytes = b"MTGM1".to_vec();
    bytes.extend(
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(control)
            .map_err(|e| NodeError::InvalidInput(e.to_string()))?,
    );
    if bytes.len() > MAX_CONTROL {
        return Err(NodeError::InvalidInput(
            "group metadata exceeds wire limit".into(),
        ));
    }
    Ok(bytes)
}
/// Replay the saved parent view only. A current index may already include
/// rule changes or ownership transfers outside this committed action.
pub(in crate::node) fn saved_recall_grant(
    view: &super::join_history::View<'_>,
    target: EventId,
) -> Option<EventId> {
    for event in view.canonical_prefix(target)?.iter().rev() {
        if let Some(Control::RecallMode { enabled }) = decode(event)
            && view.owner_authorized(event)
        {
            return enabled.then_some(event.id);
        }
    }
    None
}
fn decode(event: &Event) -> Option<Control> {
    if event.kind != EventKind::ChannelMetadata || event.ciphertext.len() > MAX_CONTROL {
        return None;
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_CONTROL as u64)
        .reject_trailing_bytes()
        .deserialize(event.ciphertext.strip_prefix(b"MTGM1")?)
        .ok()
}
fn validate_content(field: Field, content: Option<&str>) -> Result<(), NodeError> {
    let Some(content) = content else {
        return Ok(());
    };
    if field == Field::Announcement {
        if content.len() > MAX_ANNOUNCEMENT || content.trim().is_empty() || content.contains('\0') {
            return Err(NodeError::InvalidInput(
                "announcement must contain text and fit within 4096 UTF-8 bytes".into(),
            ));
        }
        return Ok(());
    }
    if content.len() > MAX_COVER {
        return Err(NodeError::InvalidInput(
            "group photo must fit within 32768 bytes".into(),
        ));
    }
    let Some((mime, data)) = content.split_once(";base64,") else {
        return Err(NodeError::InvalidInput("invalid group photo".into()));
    };
    let format = match mime {
        "data:image/jpeg" => image::ImageFormat::Jpeg,
        "data:image/png" => image::ImageFormat::Png,
        "data:image/webp" => image::ImageFormat::WebP,
        _ => {
            return Err(NodeError::InvalidInput(
                "unsupported group photo format".into(),
            ));
        }
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| NodeError::InvalidInput("invalid group photo encoding".into()))?;
    let dimensions = image::ImageReader::with_format(std::io::Cursor::new(&bytes), format)
        .into_dimensions()
        .map_err(|_| NodeError::InvalidInput("invalid group photo dimensions".into()))?;
    if dimensions.0 == 0
        || dimensions.1 == 0
        || dimensions.0 > 256
        || dimensions.1 > 256
        || image::load_from_memory_with_format(&bytes, format).is_err()
    {
        return Err(NodeError::InvalidInput(
            "group photo must be a valid image no larger than 256 by 256".into(),
        ));
    }
    Ok(())
}
impl Node {
    #[cfg(test)]
    fn metadata_events(&self, channel: ConversationId) -> Result<Vec<Event>, LogError> {
        self.log.lock().expect("log lock").events(&channel)
    }
    fn pending_metadata() -> ChannelMetadata {
        ChannelMetadata {
            query_pending: true,
            ..ChannelMetadata::default()
        }
    }
    fn prepare_metadata_projection(
        &self,
        repository: &crate::eventlog::repository::EventRepository,
        channel: ConversationId,
        budget: &mut indexed::Budget,
    ) -> Result<bool, LogError> {
        match self.channel_checkpoints.source_binding(channel) {
            Ok(Some(_)) => Ok(true),
            Ok(None) | Err(LogError::StaleCursor) => {
                if budget.exhausted() {
                    return Ok(false);
                }
                let work = self.channel_checkpoints.project_step_with_budget(
                    repository,
                    &self.identity,
                    channel,
                    budget.preparation(),
                )?;
                budget.charge(work)?;
                if work.rows != 0 || work.edges != 0 || work.bytes != 0 {
                    self.channel_recovery_notify.notify_one();
                }
                Ok(work.ready)
            }
            Err(error) => Err(error),
        }
    }
    fn selected_metadata_state(
        &self,
        channel: ConversationId,
    ) -> Result<crate::channel::ChannelState, NodeError> {
        let state = self
            .channel_checkpoints
            .current_state(channel)?
            .ok_or_else(|| NodeError::Channel("unknown channel".into()))?;
        let projection = self
            .channel_checkpoints
            .published_projection(channel)?
            .ok_or(LogError::StaleCursor)?;
        if !self.channel_identity_is_current_in(&state, &projection) {
            return Err(NodeError::Authorization(
                "accepted group membership required".into(),
            ));
        }
        Ok(state)
    }
    #[cfg(test)]
    pub(super) fn clear_metadata_display_values_for_test(&self) {
        self.group_metadata_cache
            .lock()
            .expect("metadata cache lock")
            .values
            .clear();
    }

    pub(super) fn recall_index_ready(&self, channel: ConversationId) -> Result<bool, LogError> {
        let log = self.log.lock().expect("log lock");
        self.recall_index_ready_locked(&log, channel)
    }

    pub(super) fn recall_index_ready_locked(
        &self,
        log: &crate::eventlog::PersistentEventLog,
        channel: ConversationId,
    ) -> Result<bool, LogError> {
        if !log.requires_channel_v5(&channel)? {
            return Ok(true);
        }
        let mut budget = indexed::Budget::default();
        let indexed::Progress::Ready(index) =
            indexed::Index::open(self, log.repository()?, channel, &mut budget)?
        else {
            return Ok(false);
        };
        index.advance(&mut budget)
    }

    // Only the signed mode is visible before joining. Never hydrate group
    // photos, announcement keys or text for an invitation.
    pub fn group_recall_policy(
        &self,
        channel: ConversationId,
    ) -> Result<super::RecallPolicy, NodeError> {
        self.require_live_chat(channel)?;
        let (invited, can_manage) = {
            let book = self.channels.lock().expect("channels lock");
            let state = book
                .state(&channel)
                .ok_or_else(|| NodeError::Channel("unknown channel".into()))?;
            let invited = state.pending_invite() && self.channel_identity_matches_account(state);
            if !invited && !self.channel_identity_is_current(state)? {
                return Err(NodeError::Authorization("membership required".into()));
            }
            (
                invited,
                !invited && self.channel_identity_can_manage(state)?,
            )
        };
        let mut value = super::RecallPolicy {
            can_manage,
            ..Default::default()
        };
        let log = self.log.lock().expect("log lock");
        if !log.requires_channel_v5(&channel)? {
            return Ok(value);
        }
        value.loading = true;
        let mut budget = indexed::Budget::default();
        if !self.prepare_metadata_projection(log.repository()?, channel, &mut budget)? {
            return Ok(value);
        }
        if !invited {
            self.selected_metadata_state(channel)?;
        }
        let indexed::Progress::Ready(index) =
            indexed::Index::open(self, log.repository()?, channel, &mut budget)?
        else {
            return Ok(value);
        };
        if !index.advance(&mut budget)? {
            return Ok(value);
        }
        if let Some((id, enabled)) = index.recall_rule()? {
            value.revision = Some(id.to_hex());
            value.enabled = enabled;
            if !invited {
                value.changes = index.recall_changes()?;
            }
        }
        index.check_source()?;
        value.loading = false;
        Ok(value)
    }

    pub fn channel_metadata(&self, channel: ConversationId) -> Result<ChannelMetadata, NodeError> {
        use indexed::Progress;
        self.require_live_chat(channel)?;
        #[cfg(test)]
        {
            let hook = self
                .channel_metadata_read_test_hook
                .lock()
                .expect("metadata read hook lock")
                .take();
            if let Some(hook) = hook {
                hook();
            }
        }
        // Installation takes Book before the source log, including groups
        // with no metadata publication. Keep that order during classification.
        let book = self.channels.lock().expect("channels lock");
        let log = self.log.lock().expect("log lock");
        if !log.requires_channel_v5(&channel)? {
            let state = book
                .state(&channel)
                .ok_or_else(|| NodeError::Channel("unknown channel".into()))?;
            if !state.is_accepted_member(&self.user_id())
                || !self.channel_identity_matches_account(state)
            {
                return Err(NodeError::Authorization(
                    "accepted group membership required".into(),
                ));
            }
            return Ok(ChannelMetadata::default());
        }
        drop(book);
        let mut budget = indexed::Budget::default();
        if !self.prepare_metadata_projection(log.repository()?, channel, &mut budget)? {
            return Ok(Self::pending_metadata());
        }
        match self.selected_metadata_state(channel) {
            Err(NodeError::Log(LogError::StaleCursor)) => return Ok(Self::pending_metadata()),
            result => {
                result?;
            }
        }
        let index = match indexed::Index::open(self, log.repository()?, channel, &mut budget)? {
            Progress::Pending => return Ok(Self::pending_metadata()),
            Progress::Ready(index) => index,
        };
        let account = self.account_id();
        let identity = self.identity.public();
        if let Some(cached) = self
            .group_metadata_cache
            .lock()
            .expect("metadata cache lock")
            .values
            .iter()
            .find(|c| {
                c.channel == channel
                    && c.source == index.stamp
                    && c.account == account
                    && c.identity == identity
            })
        {
            index.check_source()?;
            return Ok(cached.value.clone());
        }
        if !index.advance(&mut budget)? {
            return Ok(Self::pending_metadata());
        }
        let cover_id = index.publications(Field::Cover, 1)?.first().copied();
        let announcements = index.publications(Field::Announcement, MAX_HISTORY)?;
        let mut value = ChannelMetadata::default();
        if let Some((id, enabled)) = index.recall_rule()? {
            value.recall_revision = Some(id.to_hex());
            value.unlimited_recall = enabled;
        }
        if let Some(id) = cover_id {
            let publication = match index.load(id, &mut budget)? {
                Progress::Ready(value) => value,
                Progress::Pending => return Ok(Self::pending_metadata()),
            };
            value.cover = match index.value(&publication, &mut budget)? {
                Progress::Ready(value) => value,
                Progress::Pending => return Ok(Self::pending_metadata()),
            };
            value.cover_pending = value.cover.is_none();
        }
        for (position, id) in announcements.into_iter().enumerate() {
            let publication = match index.load(id, &mut budget)? {
                Progress::Ready(value) => value,
                Progress::Pending => return Ok(Self::pending_metadata()),
            };
            let selected = match index.value(&publication, &mut budget)? {
                Progress::Ready(value) => value,
                Progress::Pending => return Ok(Self::pending_metadata()),
            };
            if position == 0 {
                value.announcement_pending = selected.is_none();
                value.announcement = selected.clone();
            }
            if let Some(selected) = selected {
                value.announcement_history.push(selected);
            }
        }
        value.announcement_history.reverse();
        index.check_source()?;
        let mut cache = self
            .group_metadata_cache
            .lock()
            .expect("metadata cache lock");
        cache.values.retain(|c| c.channel != channel);
        if cache.values.len() == 64 {
            cache.values.pop_front();
        }
        cache.values.push_back(CachedMetadata {
            channel,
            source: index.stamp,
            account,
            identity,
            value: value.clone(),
        });
        Ok(value)
    }
    pub async fn set_channel_cover_if(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        content: Option<&str>,
        expected_revision: Option<EventId>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        self.accept_channel_cover_if(channel, content, expected_revision, authorize)?
            .flush()
            .await;
        Ok(())
    }

    pub fn accept_channel_cover_if(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        content: Option<&str>,
        expected_revision: Option<EventId>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<ChannelMetadataDispatch, NodeError> {
        self.accept_channel_metadata_if(
            channel,
            Field::Cover,
            content,
            expected_revision,
            authorize,
        )
    }
    pub async fn set_channel_announcement_if(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        content: Option<&str>,
        expected_revision: Option<EventId>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        self.accept_channel_announcement_if(channel, content, expected_revision, authorize)?
            .flush()
            .await;
        Ok(())
    }

    pub fn accept_channel_announcement_if(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        content: Option<&str>,
        expected_revision: Option<EventId>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<ChannelMetadataDispatch, NodeError> {
        self.accept_channel_metadata_if(
            channel,
            Field::Announcement,
            content,
            expected_revision,
            authorize,
        )
    }
    pub async fn set_group_recall_mode_if(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        enabled: bool,
        expected: Option<&str>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let mut recipients = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            self.require_live_chat(channel)?;
            if !self.channel_can_manage(channel)? {
                return Err(NodeError::Authorization(
                    "only the current owner can change recall policy".into(),
                ));
            }
            let (source, state) = {
                let log = self.log.lock().expect("log lock");
                let mut budget = indexed::Budget::default();
                let indexed::Progress::Ready(index) =
                    indexed::Index::open(self, log.repository()?, channel, &mut budget)?
                else {
                    return Err(NodeError::RequestConflict);
                };
                if !index.advance(&mut budget)? {
                    return Err(NodeError::RequestConflict);
                }
                let current = index.recall_rule()?;
                if current.map(|(id, _)| id.to_hex()).as_deref() != expected
                    || current.is_some_and(|(_, on)| on) == enabled
                {
                    return Err(NodeError::RequestConflict);
                }
                let state = self.selected_metadata_state(channel)?;
                if state.is_dissolved() {
                    return Err(NodeError::RequestConflict);
                }
                index.check_source()?;
                (index.source, state)
            };
            self.append_channel_control_from_source(
                &source,
                EventKind::ChannelMetadata,
                encode(&Control::RecallMode { enabled })?,
            )?;
            let _ = self.channel_changes.send(channel);
            recipients = Some(state.members().to_vec());
            Ok(())
        })?;
        if let Some(members) = recipients {
            self.distribute_channel(channel, &members).await;
        }
        Ok(())
    }
    fn accept_channel_metadata_if(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        field: Field,
        content: Option<&str>,
        expected_revision: Option<EventId>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<ChannelMetadataDispatch, NodeError> {
        validate_content(field, content)?;
        let mut recipients = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            self.require_live_chat(channel)?;
            if !self.channel_can_manage(channel)? {
                return Err(NodeError::Authorization(
                    "only the active group owner can publish group metadata".into(),
                ));
            }
            let (state, source, unchanged) = {
                use indexed::Progress;
                let log = self.log.lock().expect("log lock");
                let mut budget = indexed::Budget::default();
                if !self.prepare_metadata_projection(log.repository()?, channel, &mut budget)? {
                    return Err(NodeError::Channel("group metadata is still loading".into()));
                }
                let state = self.selected_metadata_state(channel)?;
                if state.is_dissolved() {
                    return Err(NodeError::Channel("group is dissolved".into()));
                }
                let index =
                    match indexed::Index::open(self, log.repository()?, channel, &mut budget)? {
                        Progress::Ready(index) => index,
                        Progress::Pending => {
                            return Err(NodeError::Channel(
                                "group metadata is still loading".into(),
                            ));
                        }
                    };
                if !index.advance(&mut budget)? {
                    return Err(NodeError::Channel("group metadata is still loading".into()));
                }
                let latest = index.publications(field, 1)?.first().copied();
                if latest != expected_revision {
                    return Err(NodeError::RequestConflict);
                }
                let unchanged = if let Some(id) = latest {
                    let selected = match index.load(id, &mut budget)? {
                        Progress::Ready(value) => value,
                        Progress::Pending => {
                            return Err(NodeError::Channel(
                                "group metadata is still loading".into(),
                            ));
                        }
                    };
                    match index.value(&selected, &mut budget)? {
                        Progress::Ready(value) => {
                            value.is_some_and(|v| v.content.as_deref() == content)
                        }
                        Progress::Pending => {
                            return Err(NodeError::Channel(
                                "group metadata is still loading".into(),
                            ));
                        }
                    }
                } else {
                    false
                };
                index.check_source()?;
                (state, index.source, unchanged)
            };
            if unchanged {
                return Ok(());
            }
            let members: Vec<_> = std::iter::once(self.identity.public())
                .chain(
                    state
                        .members()
                        .iter()
                        .filter(|m| {
                            **m != self.identity.public() && state.is_accepted_member(&m.user_id())
                        })
                        .cloned(),
                )
                .take(MAX_RECIPIENTS)
                .collect();
            let key = GroupKey::generate();
            let mut plaintext = bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .serialize(&content.map(str::to_owned))
                .map_err(|e| NodeError::InvalidInput(e.to_string()))?;
            let ciphertext = seal_channel_message(&key, &plaintext)
                .map_err(|e| NodeError::Channel(e.to_string()))?;
            zeroize::Zeroize::zeroize(&mut plaintext);
            let keys = SealedPayload::seal(&self.identity, &members, key.as_bytes())
                .map_err(|e| NodeError::Channel(e.to_string()))?;
            self.append_channel_control_from_source(
                &source,
                EventKind::ChannelMetadata,
                encode(&Control::Publish {
                    field,
                    keys,
                    ciphertext,
                })?,
            )?;
            let _ = self.channel_changes.send(channel);
            recipients = Some(state.members().to_vec());
            Ok(())
        })?;
        Ok(ChannelMetadataDispatch {
            node: self.clone(),
            channel,
            recipients,
        })
    }
    /// Bounded existing control worker; no additional network loop. Any accepted
    /// holder can share the current metadata keys after the owner goes offline.
    pub(super) fn retry_group_metadata(&self) -> Result<Vec<ConversationId>, NodeError> {
        self.retry_group_metadata_inner(false)
            .map(|(channels, _)| channels)
    }

    pub(super) fn note_group_metadata_recovery_input(&self) {
        let mut cache = self
            .group_metadata_cache
            .lock()
            .expect("metadata cache lock");
        if cache.recovery_active {
            cache.recovery_resweep = true;
        } else {
            cache.recovery_complete = false;
        }
    }

    pub(super) fn retry_group_metadata_turn(
        &self,
    ) -> Result<(Vec<ConversationId>, bool), NodeError> {
        let result = self.retry_group_metadata_inner(true);
        let mut cache = self
            .group_metadata_cache
            .lock()
            .expect("metadata cache lock");
        match &result {
            Ok((_, more)) => cache.recovery_complete = !more,
            Err(_) => {
                cache.recovery_complete = false;
                cache.recovery_resweep = true;
            }
        }
        result
    }

    fn retry_group_metadata_inner(
        &self,
        owned_turn: bool,
    ) -> Result<(Vec<ConversationId>, bool), NodeError> {
        use indexed::Progress;
        if owned_turn
            && self
                .group_metadata_cache
                .lock()
                .expect("metadata cache lock")
                .recovery_complete
        {
            return Ok((Vec::new(), false));
        }
        #[cfg(test)]
        if owned_turn {
            self.trace_account_client(&self.identity.public(), || {
                "channel_recovery_metadata_entered".into()
            });
        }
        let _membership = self
            .channel_membership_commit
            .lock()
            .expect("channel membership commit lock");
        let (after, upper) = {
            let mut cache = self
                .group_metadata_cache
                .lock()
                .expect("metadata cache lock");
            if owned_turn {
                if !cache.recovery_active {
                    cache.recovery_upper = self.channel_checkpoints.current_upper()?;
                    cache.recovery_after = None;
                    cache.recovery_active = true;
                }
                (cache.recovery_after, cache.recovery_upper)
            } else {
                (cache.after_channel, None)
            }
        };
        let mut states = self.channel_checkpoints.current_page(after)?;
        if owned_turn {
            states.retain(|state| {
                upper.is_some_and(|upper| state.id().as_bytes() <= upper.as_bytes())
            });
        }
        if states.is_empty() && after.is_some() && !owned_turn {
            states = self.channel_checkpoints.current_page(None)?;
        }
        if states.is_empty() {
            let mut cache = self
                .group_metadata_cache
                .lock()
                .expect("metadata cache lock");
            if owned_turn {
                cache.recovery_active = false;
                cache.recovery_after = None;
            } else {
                cache.after_channel = None;
            }
            let more = owned_turn && std::mem::take(&mut cache.recovery_resweep);
            return Ok((Vec::new(), more));
        }
        let page_full = states.len() == 32;
        let mut more = false;
        let mut changed = Vec::new();
        let mut send_budget = 8;
        let mut budget = indexed::Budget::default();
        for state in states {
            if budget.exhausted() {
                more = true;
                break;
            }
            let channel = state.id();
            {
                let mut cache = self
                    .group_metadata_cache
                    .lock()
                    .expect("metadata cache lock");
                if owned_turn {
                    cache.recovery_after = Some(channel);
                } else {
                    cache.after_channel = Some(channel);
                }
            }
            if state.is_dissolved()
                || !self.network_assistance().shares_messages()
                || !self.channel_replica_enabled(channel, &self.user_id())
            {
                continue;
            }
            let before_budget = budget;
            let continuing;
            let prepared = {
                let log = self.log.lock().expect("log lock");
                if !log.requires_channel_v5(&channel)? {
                    continue;
                }
                match self.channel_checkpoints.source_binding(channel) {
                    Ok(Some(_)) => {}
                    Ok(None) | Err(LogError::StaleCursor) => {
                        if !self.prepare_metadata_projection(
                            log.repository()?,
                            channel,
                            &mut budget,
                        )? {
                            if budget != before_budget {
                                self.group_metadata_cache
                                    .lock()
                                    .expect("metadata cache lock")
                                    .recovery_resweep = true;
                            }
                            continue;
                        }
                    }
                    Err(error) => return Err(error.into()),
                }
                let state = match self.selected_metadata_state(channel) {
                    Ok(state) => state,
                    Err(
                        NodeError::Authorization(_)
                        | NodeError::Channel(_)
                        | NodeError::Log(LogError::StaleCursor),
                    ) => continue,
                    Err(error) => return Err(error),
                };
                if state.is_dissolved() {
                    continue;
                }
                let index =
                    match indexed::Index::open(self, log.repository()?, channel, &mut budget)? {
                        Progress::Pending => {
                            if budget != before_budget {
                                self.group_metadata_cache
                                    .lock()
                                    .expect("metadata cache lock")
                                    .recovery_resweep = true;
                            }
                            continue;
                        }
                        Progress::Ready(index) => index,
                    };
                if self
                    .group_metadata_cache
                    .lock()
                    .expect("metadata cache lock")
                    .reconciled
                    .contains(&(channel, index.stamp))
                {
                    continue;
                }
                if !index.advance(&mut budget)? {
                    if budget != before_budget {
                        self.group_metadata_cache
                            .lock()
                            .expect("metadata cache lock")
                            .recovery_resweep = true;
                    }
                    continue;
                }
                let mut prepared = None;
                let mut pending = false;
                for field in [Field::Cover, Field::Announcement] {
                    let Some(id) = index.publications(field, 1)?.first().copied() else {
                        continue;
                    };
                    let publication = match index.load(id, &mut budget)? {
                        Progress::Ready(value) => value,
                        Progress::Pending => {
                            pending = true;
                            break;
                        }
                    };
                    let key = match index.key(&publication, &mut budget)? {
                        Progress::Ready(Some(key)) => key,
                        Progress::Ready(None) => continue,
                        Progress::Pending => {
                            pending = true;
                            break;
                        }
                    };
                    for recipient in state
                        .members()
                        .iter()
                        .filter(|m| state.is_accepted_member(&m.user_id()))
                    {
                        if publication
                            .keys
                            .entries
                            .iter()
                            .any(|e| e.user_id == recipient.user_id())
                            || index.already_released(id, recipient)?
                        {
                            continue;
                        }
                        let sealed_key =
                            crate::dm::seal(&self.identity, &recipient.x25519_pub, key.as_bytes())
                                .map_err(NodeError::Seal)?;
                        prepared = Some((
                            index.source,
                            encode(&Control::Release {
                                publication: id,
                                recipient: recipient.clone(),
                                sealed_key,
                            })?,
                        ));
                        break;
                    }
                    if prepared.is_some() {
                        break;
                    }
                }
                index.check_source()?;
                continuing = pending && budget != before_budget;
                if !pending && prepared.is_none() {
                    let mut cache = self
                        .group_metadata_cache
                        .lock()
                        .expect("metadata cache lock");
                    cache.reconciled.retain(|(id, _)| *id != channel);
                    if cache.reconciled.len() == 64 {
                        cache.reconciled.pop_front();
                    }
                    cache.reconciled.push_back((channel, index.stamp));
                }
                prepared
            };
            if continuing {
                self.group_metadata_cache
                    .lock()
                    .expect("metadata cache lock")
                    .recovery_resweep = true;
            }
            if let Some((source, payload)) = prepared {
                self.append_channel_control_from_source(
                    &source,
                    EventKind::ChannelMetadata,
                    payload,
                )?;
                changed.push(channel);
                let _ = self.channel_changes.send(channel);
                send_budget -= 1;
                if send_budget == 0 {
                    more = true;
                    break;
                }
            }
        }
        more |= page_full;
        if owned_turn && !more {
            let mut cache = self
                .group_metadata_cache
                .lock()
                .expect("metadata cache lock");
            cache.recovery_after = None;
            cache.recovery_active = false;
            more = std::mem::take(&mut cache.recovery_resweep);
        }
        Ok((changed, more))
    }
}

#[cfg(test)]
#[path = "group_metadata_tests.rs"]
mod tests;
