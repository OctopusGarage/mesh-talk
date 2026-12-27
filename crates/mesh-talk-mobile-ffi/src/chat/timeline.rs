//! Project bounded slices of Core's canonical history. No second transcript
//! or time-based cursor. A missing message never resolves to a nearby one.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::{HistoryEntry, SearchContext, SearchReference};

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

impl State {
    pub(super) fn display_messages(&self, account: &str, rows: Vec<HistoryEntry>) -> Vec<Message> {
        let unread = self.unread(account);
        let now = self.node.expiry_now();
        rows.into_iter()
            .map(|entry| {
                let unavailable = !visible_text(&entry);
                Message {
                    id: hex::encode(entry.id.as_bytes()),
                    expires_in_ms: entry
                        .expires_at_ms
                        .map(|deadline| deadline.saturating_sub(now)),
                    unread: !entry.from_me
                        && unread.is_some_and(|m| m.contains_key(entry.id.as_bytes())),
                    mine: entry.from_me,
                    recalled: entry.recalled,
                    text: if unavailable {
                        String::new()
                    } else {
                        String::from_utf8_lossy(&entry.text).into_owned()
                    },
                    reply_to: entry.reply_to.map(|id| hex::encode(id.as_bytes())),
                    sent_at_ms: entry.wall_clock,
                    confirmed: entry.from_me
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
        let history_revision = self.node.account_history_revision();
        let Some(anchor) = anchor else {
            let mut messages = self.history(&account, RECENT as u32 + 1)?;
            let older = messages.len() > RECENT;
            if older {
                messages.remove(0);
            }
            return Ok(MessageWindow {
                messages,
                older,
                newer: false,
                missing: false,
                history_revision,
            });
        };
        let target = EventId::new(decode(&anchor)?);
        let Some(context) = self
            .node
            .account_history_window(&account, target)
            .map_err(unavailable)?
        else {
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
            messages: self.display_messages(&account, rows),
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

    pub fn find_messages(&self, account_id: String, query: String) -> Result<MessageMatches> {
        key(&account_id)?;
        if query.len() > 4096 || query.trim().is_empty() {
            return Err(MobileError::InvalidInput);
        }
        self.access(|state, _| {
            let matches = state
                .node
                .search_recent_account_where(&account_id, &query, MATCH_LIMIT + 1, |entry| {
                    entry.id != EventId::new([0; 32]) && visible_text(entry)
                })
                .map_err(unavailable)?;
            let truncated = matches.hits.len() > MATCH_LIMIT;
            let ids = matches
                .hits
                .into_iter()
                .take(MATCH_LIMIT)
                .filter_map(|hit| match hit.reference {
                    SearchReference::Account {
                        account_id: selected,
                        message_id: Some(id),
                    } if selected == account_id => Some(hex::encode(id.as_bytes())),
                    _ => None,
                })
                .collect();
            Ok(MessageMatches {
                ids,
                coverage: matches.per_conversation_limit as u32,
                truncated,
            })
        })
    }

    pub fn message_window(
        &self,
        account_id: String,
        anchor: Option<String>,
    ) -> Result<MessageWindow> {
        self.access(|state, _| state.window(account_id, anchor))
    }
}
