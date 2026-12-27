//! Forward retained content by identity. Core owns the operation journal, final
//! source validation, expiry, delivery queue and linked-group execution.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::{ForwardRequest, ForwardTarget, HistoryEntry};

#[derive(Clone, uniffi::Record)]
pub struct ForwardSelection {
    pub operation_id: String,
    pub source: String,
    pub anchor: Option<String>,
    pub message_ids: Vec<String>,
    pub destination: String,
    pub merged: bool,
}

#[derive(uniffi::Record)]
pub struct ForwardedLine {
    pub sender: String,
    pub sent_at_ms: u64,
    pub text: Option<String>,
}

#[derive(uniffi::Record)]
pub struct ForwardedRecord {
    pub title: String,
    pub total: u32,
    pub lines: Vec<ForwardedLine>,
}

pub(super) fn record_count(entry: &HistoryEntry) -> u32 {
    if entry.recalled || entry.protection.is_some() || entry.file.is_some() {
        return 0;
    }
    entry
        .forwarded
        .as_ref()
        .map_or(0, |record| record.messages.len() as u32)
}

#[derive(Default, uniffi::Record)]
pub struct ForwardOutcome {
    pub accepted: u32,
    pub pending: u32,
    pub failed: u32,
}

impl State {
    pub(super) fn forward_target(&mut self, target: String) -> Result<ForwardTarget> {
        let kind = if target.len() == 32 {
            key(&target)?;
            if target != self.node.account_id() && !self.known_recipient(&target)? {
                return Err(MobileError::Unavailable);
            }
            "account"
        } else {
            let id = self.active_group(&target)?;
            if self.temporary_window(id)?.is_some() {
                return Err(MobileError::Unavailable);
            }
            "channel"
        };
        if self.lan.is_none() && target != self.node.account_id() {
            self.offline_routes()?;
        }
        Ok(ForwardTarget {
            kind: kind.into(),
            target,
        })
    }
}

#[uniffi::export]
impl MobileSession {
    /// A timeline row carries only a count. Look up the exact retained card
    /// for each page. Embedded author labels have no routing authority.
    pub fn forwarded_record(
        &self,
        source: String,
        message_id: String,
        offset: u32,
    ) -> Result<ForwardedRecord> {
        self.access(|state, _| {
            let message = state.retained_message(&source, &message_id)?;
            if record_count(&message) == 0 {
                return Err(MobileError::Unavailable);
            }
            let record = message.forwarded.ok_or(MobileError::Unavailable)?;
            let total = record.messages.len() as u32;
            if offset >= total {
                return Err(MobileError::InvalidInput);
            }
            let lines = record
                .messages
                .into_iter()
                .skip(offset as usize)
                .take(10)
                .map(|item| ForwardedLine {
                    sender: item.sender_name,
                    sent_at_ms: item.wall_clock,
                    text: (item.attachment.is_none()
                        && item.sticker.is_none()
                        && item.text.len() <= MAX_TEXT)
                        .then_some(item.text),
                })
                .collect();
            Ok(ForwardedRecord {
                title: record.title,
                total,
                lines,
            })
        })
    }

    /// Mint once per confirmed selection. The timestamp is checked by Core
    /// on every attempt. The account fence also survives a local user switch.
    pub fn forward_operation_id(&self, nonce: String) -> Result<String> {
        let nonce = decode(&nonce)?;
        self.access(|s, _| {
            Ok(format!(
                "{}-{}-{}",
                submissions::now_ms()?,
                s.node.account_id(),
                hex::encode(&nonce[..8])
            ))
        })
    }

    pub fn forward_attachment(&self, selection: ForwardSelection) -> Result<ForwardOutcome> {
        if selection.message_ids.len() != 1 || selection.merged || selection.anchor.is_some() {
            return Err(MobileError::InvalidInput);
        }
        self.submit_forward(selection, true)
    }

    pub fn forward_text(&self, selection: ForwardSelection) -> Result<ForwardOutcome> {
        self.submit_forward(selection, false)
    }
}

impl MobileSession {
    fn submit_forward(
        &self,
        selection: ForwardSelection,
        attachment: bool,
    ) -> Result<ForwardOutcome> {
        self.access(|s, runtime| {
            let ForwardSelection {
                operation_id,
                source,
                anchor,
                message_ids,
                destination,
                merged,
            } = selection;
            let mut parts = operation_id.split('-');
            if parts.next().and_then(|v| v.parse::<u64>().ok()).is_none()
                || parts.next() != Some(s.node.account_id().as_str())
                || !parts
                    .next()
                    .is_some_and(|n| n.len() == 16 && hex::decode(n).is_ok())
                || parts.next().is_some()
            {
                return Err(MobileError::InvalidInput);
            }
            let source = if attachment {
                s.attachment_source(
                    source,
                    message_ids
                        .into_iter()
                        .next()
                        .ok_or(MobileError::InvalidInput)?,
                )?
            } else {
                let group = source.len() != 32;
                s.selected_text_source(source, group, anchor, message_ids)?
            };
            let target = s.forward_target(destination)?;
            let request = ForwardRequest {
                operation_id,
                source,
                destinations: vec![target.clone()],
                mode: if merged { "merged" } else { "individual" }.into(),
            };
            // Local admission only. The current session keeps commit authority
            // until the last item, without waiting for recipient confirmation.
            let result = runtime
                .block_on(s.node.forward_messages_if(request, |commit| commit()))
                .map_err(|error| match error {
                    NodeError::RequestConflict => MobileError::Conflict,
                    _ => MobileError::Unavailable,
                })?;
            let mut outcome = ForwardOutcome::default();
            for item in result.items {
                match item.status.as_str() {
                    "accepted" if item.message_id.is_some() => outcome.accepted += 1,
                    "pending" => outcome.pending += 1,
                    _ => outcome.failed += 1,
                }
            }
            if outcome.accepted > 0 && target.kind == "account" {
                s.refresh_sent_contact(target.target);
            }
            Ok(outcome)
        })
    }
}
