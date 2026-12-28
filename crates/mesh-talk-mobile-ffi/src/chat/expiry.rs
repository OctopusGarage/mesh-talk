//! Per-conversation text lifetime on this device. Only explicit preference
//! changes rewrite this file. Each send freezes its own absolute deadline.
use super::*;
use crate::MobileSession;
use mesh_talk_core::storage::record_log::EncryptedRecordLog;
use serde::{Deserialize, Serialize};

const MAGIC: &[u8; 6] = b"MTTMR1";
const MAX_TIMERS: usize = 4096;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct TextTimers {
    owner: String,
    device: String,
    choices: BTreeMap<String, u64>,
}

fn supported(ms: u64) -> bool {
    matches!(ms, 60_000 | 300_000 | 3_600_000 | 86_400_000)
}

fn valid_target(id: &str) -> bool {
    matches!(id.len(), 32 | 64)
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl State {
    fn timer_path(&self) -> std::path::PathBuf {
        self.profile.directory.join(format!(
            "text-timers-{}-{}.log",
            self.node.account_id(),
            self.node.user_id()
        ))
    }

    fn load_timers(&mut self) -> Result<&TextTimers> {
        if self.timers.is_none() {
            let owner = self.node.account_id();
            let device = self.node.user_id();
            let path = self.timer_path();
            let exists = path.try_exists().map_err(unavailable)?;
            let mut rows = if exists {
                EncryptedRecordLog::<TextTimers>::open(&path, &self.password, MAGIC)
                    .map_err(unavailable)?
                    .1
            } else {
                Vec::new()
            };
            let current = match rows.pop() {
                None if !exists => TextTimers {
                    owner,
                    device,
                    choices: BTreeMap::new(),
                },
                Some(saved)
                    if rows.is_empty()
                        && saved.owner == owner
                        && saved.device == device
                        && saved.choices.len() <= MAX_TIMERS
                        && saved.choices.iter().all(|(id, duration)| {
                            valid_target(id) && *id != owner && supported(*duration)
                        }) =>
                {
                    saved
                }
                _ => return Err(MobileError::Unavailable),
            };
            self.timers = Some(current);
        }
        self.timers
            .as_ref()
            .filter(|store| {
                store.owner == self.node.account_id() && store.device == self.node.user_id()
            })
            .ok_or(MobileError::Unavailable)
    }

    fn timer_target(&mut self, target: &str, edit: bool) -> Result<()> {
        if target.len() == 32 {
            key(target)?;
            if target == self.node.account_id() || (edit && !self.listed_contact(target)?) {
                return Err(MobileError::InvalidInput);
            }
        } else {
            let id = self.active_group(target)?;
            if self.temporary_window(id)?.is_some() {
                return Err(MobileError::Unavailable);
            }
        }
        Ok(())
    }

    // Retries of a staged operation bypass the current choice and compare
    // against the original deadline instead. Never silently fall back to Keep.
    pub(super) fn check_text_deadline(
        &mut self,
        target: &str,
        deadline: Option<u64>,
    ) -> Result<()> {
        if target == self.node.account_id() {
            return if deadline.is_none() {
                Ok(())
            } else {
                Err(MobileError::InvalidInput)
            };
        }
        let now = self.node.expiry_now();
        let duration = self.load_timers()?.choices.get(target).copied();
        match (duration, deadline) {
            (None, None) => Ok(()),
            (Some(ms), Some(at)) if now < at && at <= now.saturating_add(ms) => Ok(()),
            _ => Err(MobileError::Conflict),
        }
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn text_expiry(&self, target: String) -> Result<Option<u64>> {
        self.access(|s, _| {
            s.timer_target(&target, false)?;
            Ok(s.load_timers()?.choices.get(&target).copied())
        })
    }

    pub fn set_text_expiry(&self, target: String, duration_ms: Option<u64>) -> Result<()> {
        if duration_ms.is_some_and(|ms| !supported(ms)) {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, _| {
            s.timer_target(&target, true)?;
            let current = s.load_timers()?;
            if current.choices.get(&target).copied() == duration_ms {
                return Ok(());
            }
            let mut next = current.clone();
            if let Some(ms) = duration_ms {
                next.choices.insert(target, ms);
                if next.choices.len() > MAX_TIMERS {
                    return Err(MobileError::Unavailable);
                }
            } else {
                next.choices.remove(&target);
            }
            super::snapshot::publish(&s.timer_path(), &s.password, MAGIC, &next)?;
            s.timers = Some(next);
            Ok(())
        })
    }
}
