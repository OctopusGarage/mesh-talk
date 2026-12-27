//! Android chooses a rule. Core signs the invitation, advances the deadline
//! on eligible activity and retains the terminal marker after cleanup.
use super::*;
use mesh_talk_core::node::{TemporaryChat, TemporaryChatInfo};

#[derive(uniffi::Record)]
pub struct TemporaryRule {
    pub idle_minutes: Option<u32>,
    /// With an idle interval, this is the optional absolute ceiling from creation.
    pub duration_minutes: Option<u32>,
    pub until_ms: Option<u64>,
}

impl TemporaryRule {
    pub(super) fn resolve(self, now: u64) -> Result<TemporaryChat> {
        fn millis(value: u32) -> Result<u64> {
            if !(1..=365 * 1440).contains(&value) {
                return Err(MobileError::InvalidInput);
            }
            Ok(u64::from(value) * 60_000)
        }
        match (self.idle_minutes, self.duration_minutes, self.until_ms) {
            (Some(idle), limit, None) if limit.is_none_or(|cap| cap >= idle) => {
                Ok(TemporaryChat::Idle {
                    duration_ms: millis(idle)?,
                    max_lifetime_ms: limit.map(millis).transpose()?,
                })
            }
            (None, Some(duration), None) => Ok(TemporaryChat::Duration {
                duration_ms: millis(duration)?,
            }),
            (None, None, Some(at_ms))
                if (1..=365 * 86_400_000).contains(&at_ms.saturating_sub(now)) =>
            {
                Ok(TemporaryChat::Until { at_ms })
            }
            _ => Err(MobileError::InvalidInput),
        }
    }
}

#[derive(uniffi::Record)]
pub struct TemporaryWindow {
    pub fixed_pair: bool,
    pub idle_ms: Option<u64>,
    pub hard_deadline_ms: Option<u64>,
    pub expires_at_ms: u64,
    pub remaining_ms: u64,
}

impl TemporaryWindow {
    pub(super) fn snapshot(info: TemporaryChatInfo, now: u64) -> Self {
        Self {
            fixed_pair: info.fixed_pair,
            idle_ms: info.idle_ms,
            hard_deadline_ms: info.hard_deadline_ms,
            expires_at_ms: info.expires_at_ms,
            remaining_ms: info.expires_at_ms.saturating_sub(now),
        }
    }
}

impl State {
    pub(in crate::chat) fn temporary_window(
        &self,
        id: ConversationId,
    ) -> Result<Option<TemporaryWindow>> {
        Ok(self
            .node
            .temporary_chat_info(id)
            .map_err(unavailable)?
            .map(|info| TemporaryWindow::snapshot(info, self.node.expiry_now())))
    }
}
