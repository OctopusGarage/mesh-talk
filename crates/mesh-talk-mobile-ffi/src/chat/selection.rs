//! Resolve an exact, bounded selection from current history. The host never
//! supplies message bodies or establishes their order or visibility.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::{FavoriteSource, SearchContext};
use std::collections::BTreeSet;

const CLIPBOARD_BYTES: usize = 128 * 1024;

#[uniffi::export]
impl MobileSession {
    pub fn copy_messages(
        &self,
        target: String,
        anchor: Option<String>,
        message_ids: Vec<String>,
    ) -> Result<Vec<String>> {
        self.access(|s, _| {
            let rows = s.selected_text(&target, target.len() != 32, anchor, message_ids)?;
            let mut bytes = rows.len() - 1; // One newline between messages.
            rows.into_iter()
                .map(|row| {
                    if row.expires_in_ms.is_some() {
                        return Err(MobileError::Unavailable);
                    }
                    bytes += row.text.len();
                    if bytes > CLIPBOARD_BYTES {
                        return Err(MobileError::InvalidInput);
                    }
                    Ok(row.text)
                })
                .collect()
        })
    }
}

impl State {
    pub(super) fn selected_text_source(
        &self,
        target: String,
        is_group: bool,
        anchor: Option<String>,
        message_ids: Vec<String>,
    ) -> Result<FavoriteSource> {
        let rows = self.selected_text(&target, is_group, anchor, message_ids)?;
        Ok(FavoriteSource {
            kind: if is_group { "channel" } else { "account" }.into(),
            target,
            message_ids: rows.into_iter().map(|message| message.id).collect(),
        })
    }

    fn selected_text(
        &self,
        target: &str,
        is_group: bool,
        anchor: Option<String>,
        message_ids: Vec<String>,
    ) -> Result<Vec<Message>> {
        if message_ids.is_empty()
            || message_ids.len() >= SearchContext::SIDE_LIMIT * 2
            || message_ids.iter().any(|id| decode(id).is_err())
        {
            return Err(MobileError::InvalidInput);
        }
        let current = if is_group {
            let channel = self.active_group(target)?;
            if self.temporary_window(channel)?.is_some() {
                return Err(MobileError::Unavailable);
            }
            self.read_window(MessageDestination::Channel(channel), anchor)?
        } else {
            self.window(target.to_owned(), anchor)?
        };
        // Missing, redacted or duplicate IDs invalidate the whole selection.
        let requested: BTreeSet<_> = message_ids.iter().collect();
        let ordered: Vec<_> = current
            .messages
            .into_iter()
            .filter(|message| !message.unavailable && requested.contains(&message.id))
            .collect();
        if ordered.len() != message_ids.len() {
            return Err(MobileError::Unavailable);
        }
        Ok(ordered)
    }
}
