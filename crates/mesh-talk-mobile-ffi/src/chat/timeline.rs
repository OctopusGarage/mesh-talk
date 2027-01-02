//! Project bounded slices of Core's canonical history. No second transcript
//! or time-based cursor. A missing message never resolves to a nearby one.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::{HistoryEntry, SearchContext, SearchReference, SearchText};

const RECENT: usize = 40;
const MATCH_LIMIT: usize = 200;

/// Search navigation retains exact IDs only. Each jump rechecks visibility
/// and reads the body from the current, redacted conversation projection.
#[derive(uniffi::Record)]
pub struct MessageMatches {
    pub ids: Vec<String>,
    pub coverage: u32,
    pub truncated: bool,
}

#[derive(Default, uniffi::Record)]
pub struct MessageWindow {
    pub messages: Vec<Message>,
    pub calls: Vec<CallLine>,
    pub older: bool,
    pub newer: bool,
    pub missing: bool,
    pub history_revision: u64,
}

pub(super) fn visible_text(entry: &HistoryEntry) -> bool {
    !entry.recalled
        && entry.protection.is_none()
        && entry.file.is_none()
        && entry.forwarded.is_none()
        && entry.text.len() <= MAX_TEXT
}

// Search may match the visible metadata of a sticker. It does not make the
// attachment a text message for copying, quoting or forwarding.
fn searchable_text(entry: &HistoryEntry) -> Option<SearchText> {
    if entry.id == EventId::new([0; 32]) {
        return None;
    }
    if visible_text(entry) {
        return Some(SearchText::Body);
    }
    if entry.recalled || entry.protection.is_some() || entry.forwarded.is_some() {
        return None;
    }
    let card = attachments::StickerCard::read(entry.file.as_ref()?)?;
    Some(SearchText::Label(match card.label {
        Some(label) => format!("{label} {}", card.fallback),
        None => card.fallback,
    }))
}

impl State {
    pub(super) fn retained_message(&self, source: &str, message_id: &str) -> Result<HistoryEntry> {
        let entry = self.redacted_entry(source, message_id)?;
        if entry.protection.is_some() {
            return Err(MobileError::Unavailable);
        }
        Ok(entry)
    }

    pub(super) fn redacted_entry(&self, source: &str, message_id: &str) -> Result<HistoryEntry> {
        let target = EventId::new(decode(message_id)?);
        let context = if source.len() == 32 {
            key(source)?;
            self.node.account_history_window(source, target)
        } else {
            let group = self.readable_group(source)?;
            self.node.channel_history_window(group, target)
        }
        .map_err(unavailable)?
        .ok_or(MobileError::Unavailable)?;
        context
            .messages
            .into_iter()
            .find(|entry| entry.id == target && !entry.recalled)
            .ok_or(MobileError::Unavailable)
    }

    pub(super) fn display_messages(
        &self,
        destination: &MessageDestination,
        rows: Vec<HistoryEntry>,
    ) -> Vec<Message> {
        let unread = match destination {
            MessageDestination::Account(peer) => self.unread(peer),
            MessageDestination::Channel(group) => self.unread(&hex::encode(group.as_bytes())),
        };
        // Resolve only visible authors. A device name is never routing or
        // membership evidence and local contact labels are never published.
        let mut authors = BTreeMap::new();
        if let MessageDestination::Channel(group) = destination {
            let selected: std::collections::BTreeSet<_> =
                rows.iter().filter(|m| !m.from_me).map(|m| &m.who).collect();
            for member in self.node.channel_members(*group) {
                let device = member.user_id();
                if selected.contains(&device)
                    && let Some(account) = self.node.channel_member_account_binding(*group, &member)
                    && let Ok(Some(name)) = self.node.account_display_name(&account)
                {
                    authors.insert(device, name);
                }
            }
        }
        // One bounded snapshot for the displayed window. Office custody
        // must never advance the recipient confirmation indicator.
        let custody = match destination {
            MessageDestination::Account(peer) => {
                let outgoing = rows
                    .iter()
                    .filter(|row| row.from_me && !row.recalled)
                    .map(|row| row.id)
                    .collect::<Vec<_>>();
                self.node.account_delivery_custody(peer, &outgoing)
            }
            MessageDestination::Channel(_) => Default::default(),
        };
        let now = self.node.expiry_now();
        rows.into_iter()
            .map(|entry| {
                let unavailable = !visible_text(&entry);
                Message {
                    protection: entry
                        .protection
                        .filter(|_| !entry.recalled)
                        .map(Protection::from),
                    attachment: attachments::file_card(&entry),
                    forwarded_count: forwarding::record_count(&entry),
                    in_custody: custody.contains_key(&entry.id),
                    id: hex::encode(entry.id.as_bytes()),
                    expires_in_ms: entry
                        .expires_at_ms
                        .map(|deadline| deadline.saturating_sub(now)),
                    unread: !entry.from_me
                        && unread.is_some_and(|m| m.contains_key(entry.id.as_bytes())),
                    author: (!entry.from_me
                        && matches!(destination, MessageDestination::Channel(_)))
                    .then(|| authors.get(&entry.who).cloned().unwrap_or(entry.who)),
                    mine: entry.from_me,
                    recalled: entry.recalled,
                    text: if unavailable {
                        String::new()
                    } else {
                        String::from_utf8_lossy(&entry.text).into_owned()
                    },
                    reply_to: entry.reply_to.map(|id| hex::encode(id.as_bytes())),
                    sent_at_ms: entry.wall_clock,
                    retained_for_ms: self.retention.remaining(entry.wall_clock, now),
                    confirmed: matches!(destination, MessageDestination::Account(_))
                        && entry.from_me
                        && self.node.delivery_status(entry.id) == Some(DeliveryStatus::Delivered),
                    unavailable,
                }
            })
            .collect()
    }

    pub(super) fn require_text(&self, account: &str, id: EventId) -> Result<()> {
        key(account)?;
        if id == EventId::new([0; 32]) {
            return Err(MobileError::InvalidInput);
        }
        let selected = self
            .node
            .account_history_window(account, id)
            .map_err(unavailable)?;
        if !selected.is_some_and(|page| page.messages.iter().any(|m| m.id == id && visible_text(m)))
        {
            return Err(MobileError::Unavailable);
        }
        Ok(())
    }

    pub(super) fn window(&self, account: String, anchor: Option<String>) -> Result<MessageWindow> {
        key(&account)?;
        self.read_window(MessageDestination::Account(account), anchor)
    }

    fn history_revision(&self, destination: &MessageDestination) -> Result<u64> {
        match destination {
            MessageDestination::Account(_) => Ok(self.node.account_history_revision()),
            MessageDestination::Channel(group) => self
                .node
                .channel_history_revision(*group)
                .map_err(unavailable),
        }
    }

    pub(super) fn history_tail(
        &self,
        destination: &MessageDestination,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>> {
        match destination {
            MessageDestination::Account(account) => self.node.account_history(account, limit),
            MessageDestination::Channel(group) => self.node.channel_history(*group, limit),
        }
        .map_err(unavailable)
    }

    pub(super) fn history_context(
        &self,
        destination: &MessageDestination,
        target: EventId,
    ) -> Result<Option<SearchContext>> {
        match destination {
            MessageDestination::Account(account) => {
                self.node.account_history_window(account, target)
            }
            MessageDestination::Channel(group) => self.node.channel_history_window(*group, target),
        }
        .map_err(unavailable)
    }

    pub(super) fn read_window(
        &self,
        destination: MessageDestination,
        anchor: Option<String>,
    ) -> Result<MessageWindow> {
        // Sample the source before reading. Group changes have their own
        // broadcast and need not advance the host's general UI watch.
        let history_revision = self.history_revision(&destination)?;
        let Some(anchor) = anchor else {
            let mut entries = self.history_tail(&destination, RECENT + 1)?;
            let older = entries.len() > RECENT;
            if older {
                entries.remove(0);
            }
            return Ok(MessageWindow {
                messages: self.display_messages(&destination, entries),
                calls: match &destination {
                    MessageDestination::Account(account) => self.call_lines(account, RECENT)?,
                    MessageDestination::Channel(_) => Vec::new(),
                },
                older,
                newer: false,
                missing: false,
                history_revision,
            });
        };
        let target = EventId::new(decode(&anchor)?);
        let context = self.history_context(&destination, target)?;
        let Some(context) = context else {
            return Ok(MessageWindow {
                missing: true,
                ..Default::default()
            });
        };
        let mut rows = context.messages;
        let at = rows
            .iter()
            .position(|entry| entry.id == target)
            .ok_or(MobileError::Unavailable)?;
        // Keep the anchor in the overlap. Use the outside result on each
        // side as evidence of another page, never as a timestamp offset.
        let newer = rows.len() > at + SearchContext::SIDE_LIMIT;
        let older = at >= SearchContext::SIDE_LIMIT;
        if newer {
            rows.pop();
        }
        if older {
            rows.remove(0);
        }
        Ok(MessageWindow {
            messages: self.display_messages(&destination, rows),
            calls: Vec::new(),
            older,
            newer,
            missing: false,
            history_revision,
        })
    }
}

#[uniffi::export]
impl MobileSession {
    /// Erase only this profile's retained text. Core owns suppression and
    /// cancellation. Never turn a stale or foreign ID into a suppression marker.
    pub fn erase_local_text(&self, account_id: String, message_id: String) -> Result<()> {
        let id = EventId::new(decode(&message_id)?);
        self.access(|s, _| {
            s.require_text(&account_id, id)?;
            // Suppression may commit before a later cleanup step fails.
            s.invalidate_chat_history();
            s.node
                .delete_account_message(&account_id, id)
                .map_err(unavailable)?;
            Ok(())
        })
    }

    /// Recheck the exact tail shown at confirmation. Core revisions are
    /// invalidation hints and need not advance on a local send.
    pub fn clear_local_history(
        &self,
        target: String,
        expected_revision: u64,
        latest_id: String,
    ) -> Result<()> {
        let latest = EventId::new(decode(&latest_id)?);
        self.access(|s, _| {
            let destination = if target.len() == 32 {
                key(&target)?;
                if s.recover_text(&target)?.is_some() {
                    return Err(MobileError::Busy);
                }
                MessageDestination::Account(target)
            } else {
                let id = s.readable_group(&target)?;
                if s.temporary_window(id)?.is_some() {
                    return Err(MobileError::Unavailable);
                }
                if !s.pending_group_operations(id)?.is_empty() {
                    return Err(MobileError::Busy);
                }
                MessageDestination::Channel(id)
            };
            if s.history_tail(&destination, 1)?.last().map(|m| m.id) != Some(latest)
                || s.history_revision(&destination)? != expected_revision
            {
                return Err(MobileError::Conflict);
            }
            // As with single-message deletion, cleanup can fail after a
            // durable suppression. Both projections must be reviewed.
            s.invalidate_chat_history();
            match destination {
                MessageDestination::Account(peer) => s.node.clear_account_conversation(&peer),
                MessageDestination::Channel(id) => s.node.clear_conversation(id),
            }
            .map_err(unavailable)?;
            Ok(())
        })
    }

    pub fn find_messages(&self, account_id: String, query: String) -> Result<MessageMatches> {
        key(&account_id)?;
        self.access(|s, _| {
            if s.contact_excluded(&account_id)? {
                return Err(MobileError::Unavailable);
            }
            s.matches_in(MessageDestination::Account(account_id), &query)
        })
    }

    pub fn find_group_messages(&self, group: String, query: String) -> Result<MessageMatches> {
        self.access(|s, _| {
            let group = s.readable_group(&group)?;
            s.matches_in(MessageDestination::Channel(group), &query)
        })
    }

    pub fn message_window(
        &self,
        account_id: String,
        anchor: Option<String>,
    ) -> Result<MessageWindow> {
        self.access(|state, _| {
            if state.contact_excluded(&account_id)? {
                return Err(MobileError::Unavailable);
            }
            state.window(account_id, anchor)
        })
    }
}

impl State {
    fn matches_in(&self, target: MessageDestination, query: &str) -> Result<MessageMatches> {
        if query.len() > 4096 || query.trim().is_empty() {
            return Err(MobileError::InvalidInput);
        }
        let matches = self
            .node
            .search_recent_conversation(&target, query, MATCH_LIMIT + 1, searchable_text)
            .map_err(unavailable)?;
        let truncated = matches.hits.len() > MATCH_LIMIT;
        let ids = matches
            .hits
            .into_iter()
            .take(MATCH_LIMIT)
            .filter_map(|hit| match (&target, hit.reference) {
                (
                    MessageDestination::Account(peer),
                    SearchReference::Account {
                        account_id,
                        message_id: Some(id),
                    },
                ) if *peer == account_id => Some(hex::encode(id.as_bytes())),
                (
                    MessageDestination::Channel(group),
                    SearchReference::Channel {
                        channel_id,
                        message_id: Some(id),
                    },
                ) if *group == channel_id => Some(hex::encode(id.as_bytes())),
                _ => None,
            })
            .collect();
        Ok(MessageMatches {
            ids,
            coverage: matches.per_conversation_limit as u32,
            truncated,
        })
    }
}
