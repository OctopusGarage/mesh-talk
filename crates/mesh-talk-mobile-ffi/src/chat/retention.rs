//! This phone's retention policy controls Core's history projection even
//! between cleanup passes. Neither the policy nor its cutoff joins sync.
use super::*;
use crate::MobileSession;
use mesh_talk_core::storage::record_log::EncryptedRecordLog;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAGIC: &[u8; 6] = b"MTHRP1";
const INTERVAL: Duration = Duration::from_secs(3600);

#[derive(uniffi::Record)]
pub struct HistoryStorage {
    pub seconds: u32,
    pub profile_bytes: Option<u64>,
    pub cleanup_pending: bool,
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
struct Policy {
    account: String,
    device: String,
    seconds: u32,
    hidden_through_ms: u64,
}

impl Policy {
    fn window_ms(&self) -> u64 {
        u64::from(self.seconds) * 1000
    }

    fn through(&self, now: u64) -> u64 {
        if self.seconds == 0 {
            self.hidden_through_ms
        } else {
            self.hidden_through_ms
                .max(now.saturating_sub(self.window_ms()))
        }
    }

    fn changed(&self, seconds: u32, now: u64) -> Self {
        // A longer window must not restore messages that expired while
        // the process was asleep, before any physical cleanup ran.
        let relax = self.seconds != 0 && (seconds == 0 || seconds > self.seconds);
        Self {
            seconds,
            hidden_through_ms: if relax {
                self.through(now)
            } else {
                self.hidden_through_ms
            },
            ..self.clone()
        }
    }

    fn path(&self, root: &Path) -> PathBuf {
        root.join(format!(
            "history-policy-{}-{}.log",
            self.account, self.device
        ))
    }
}

#[derive(Default)]
pub(crate) struct HistoryRetention {
    policy: Policy,
    next: Option<Instant>,
    cleanup_pending: bool,
}

impl HistoryRetention {
    pub(super) fn remaining(&self, sent: u64, now: u64) -> Option<u64> {
        let policy = &self.policy;
        if policy.hidden_through_ms != 0 && sent <= policy.hidden_through_ms {
            return Some(0);
        }
        (policy.seconds != 0).then(|| sent.saturating_add(policy.window_ms()).saturating_sub(now))
    }
}

fn profile_size(root: &Path) -> Option<u64> {
    // Match the desktop estimate. Never walk media directories or follow
    // symlinks. Omit a partial sum when enumeration is incomplete.
    let mut bytes = 0u64;
    for (index, entry) in fs::read_dir(root).ok()?.enumerate() {
        if index >= 4096 {
            return None;
        }
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_file() {
            bytes = bytes.checked_add(entry.metadata().ok()?.len())?;
        }
    }
    Some(bytes)
}

impl State {
    pub(crate) fn install_history_retention(&mut self) -> Result<()> {
        let mut policy = Policy {
            account: self.node.account_id(),
            device: self.node.user_id(),
            ..Default::default()
        };
        let path = policy.path(&self.profile.directory);
        if path.try_exists().map_err(unavailable)? {
            let file = fs::symlink_metadata(&path).map_err(unavailable)?;
            if !file.is_file() || !(6..=16 * 1024).contains(&file.len()) {
                return Err(MobileError::Unavailable);
            }
            let (_, mut rows) = EncryptedRecordLog::<Policy>::open(&path, &self.password, MAGIC)
                .map_err(unavailable)?;
            policy = rows
                .pop()
                .filter(|row| {
                    rows.is_empty() && row.account == policy.account && row.device == policy.device
                })
                .ok_or(MobileError::Unavailable)?;
        }
        self.node
            .set_local_history_policy(policy.window_ms(), policy.hidden_through_ms);
        // Never run a transcript scan on the unlock path.
        self.retention.next =
            (policy.seconds != 0).then(|| Instant::now() + Duration::from_secs(60));
        self.retention.policy = policy;
        Ok(())
    }

    fn cleanup_history(&mut self) {
        self.invalidate_chat_history();
        let cutoff = self
            .retention
            .policy
            .through(self.node.expiry_now())
            .saturating_add(1);
        let pending = self.node.prune_older_than(cutoff).is_err();
        self.retention.cleanup_pending = pending;
        self.retention.next =
            (pending || self.retention.policy.seconds != 0).then(|| Instant::now() + INTERVAL);
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn history_storage(&self) -> Result<HistoryStorage> {
        self.access(|s, _| {
            Ok(HistoryStorage {
                seconds: s.retention.policy.seconds,
                cleanup_pending: s.retention.cleanup_pending,
                profile_bytes: profile_size(&s.profile.directory),
            })
        })
    }

    /// An error means the edit was not installed. False means the saved
    /// visibility rule is active and physical cleanup needs another pass.
    pub fn set_history_retention(&self, expected_seconds: u32, seconds: u32) -> Result<bool> {
        self.access(|s, _| {
            let old = &s.retention.policy;
            if old.account != s.node.account_id()
                || old.device != s.node.user_id()
                || old.seconds != expected_seconds
            {
                return Err(MobileError::Conflict);
            }
            if seconds != expected_seconds {
                let next = old.changed(seconds, s.node.expiry_now());
                snapshot::publish(&next.path(&s.profile.directory), &s.password, MAGIC, &next)?;
                s.node
                    .set_local_history_policy(next.window_ms(), next.hidden_through_ms);
                s.retention.policy = next;
            } else if !s.retention.cleanup_pending {
                return Ok(true);
            }
            s.cleanup_history();
            Ok(!s.retention.cleanup_pending)
        })
    }

    /// Called on foreground entry and at the returned deadline only.
    /// Resumes cannot reset the deadline or trigger extra cleanup passes.
    pub fn maintain_history(&self) -> Result<Option<u64>> {
        self.access(|s, _| {
            if s.retention.next.is_some_and(|at| Instant::now() >= at) {
                s.cleanup_history();
            }
            Ok(s.retention.next.map(|at| {
                at.saturating_duration_since(Instant::now())
                    .as_millis()
                    .max(1) as u64
            }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_retention_preserves_the_floor_across_relaxation_and_clock_rollback() {
        let short = Policy {
            seconds: 1,
            ..Default::default()
        };
        let long = short.changed(60, 5000);
        assert_eq!(long.through(5000), 4000);
        let off = long.changed(0, 2000);
        assert_eq!(off.through(9000), 4000);
        let retention = HistoryRetention {
            policy: off,
            ..Default::default()
        };
        assert_eq!(retention.remaining(4000, 9000), Some(0));
        assert_eq!(retention.remaining(4001, 9000), None);
    }
}
