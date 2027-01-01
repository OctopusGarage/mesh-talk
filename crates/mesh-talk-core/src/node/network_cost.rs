//! Temporary transfer eligibility; never mutates signed sharing intent or retention.
pub(crate) mod daily;
use super::Node;
use crate::{eventlog::ConversationId, identity::device::PublicIdentity};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicU8, AtomicU64, Ordering},
};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub(super) struct Activity {
    pub history: Arc<AtomicU64>,
    pub files: Arc<AtomicU64>,
    pub calls: Arc<AtomicU64>,
    pub mailbox: AtomicU64,
    pub grant: AtomicU64,
    pub held: AtomicU64,
    pause_until: AtomicU64,
    pub budget: Arc<daily::Budget>,
}

#[derive(Serialize)]
pub struct AssistanceStatus {
    pub history: u64,
    pub files: u64,
    pub calls: u64,
    pub mailbox: u64,
    pub grant: u64,
    pub held: u64,
    pub pause_until: u64,
    pub daily_limit: u64,
    pub daily_used: u64,
    pub daily_reset: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Node {
    pub fn assistance_status(&self) -> AssistanceStatus {
        let a = &self.assistance_activity;
        let daily = a.budget.status();
        AssistanceStatus {
            daily_limit: daily.limit,
            daily_used: daily.used,
            daily_reset: daily.reset,
            history: a.history.load(Ordering::Relaxed),
            files: a.files.load(Ordering::Relaxed),
            calls: a.calls.load(Ordering::Relaxed),
            mailbox: a.mailbox.load(Ordering::Relaxed),
            grant: a.grant.load(Ordering::Relaxed),
            held: a.held.load(Ordering::Relaxed),
            pause_until: a.pause_until.load(Ordering::Acquire),
        }
    }

    /// The tray owns expiry notification. Admission also checks wall time after sleep.
    pub fn toggle_assistance_pause(&self) {
        let time = now();
        let _ = self.assistance_activity.pause_until.try_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |old| Some(if old > time { 0 } else { time + 3600 }),
        );
        self.assistance_activity.budget.changed.notify_one();
        self.refresh_assistance();
    }

    pub async fn wait_assistance_pause_change(&self, until: u64) {
        let budget = &self.assistance_activity.budget;
        let changed = budget.changed.notified();
        let daily = budget.status();
        let deadline = [until, if daily.limit != 0 { daily.reset } else { 0 }]
            .into_iter()
            .filter(|t| *t > 0)
            .min();
        let expired = if let Some(next) = deadline {
            tokio::select! {
                _ = changed => None,
                _ = tokio::time::sleep(std::time::Duration::from_secs(next.saturating_sub(now()))) => Some(next)
            }
        } else {
            changed.await;
            None
        };
        if until != 0 && (expired == Some(until) || until <= now()) {
            let _ = self.assistance_activity.pause_until.compare_exchange(
                until,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        if daily.limit != 0 && daily.reset <= now() && budget.reserve(0).await.is_none() {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
        self.refresh_assistance();
    }

    fn refresh_assistance(&self) {
        self.restrict_call_assistance();
        self.note_group_file_sharing_change();
        self.file_pull_notify.notify_one();
    }
}

/// Host observation, not proof of the carrier's billing or hotspot identity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum NetworkCost {
    /// Compatibility default for SDK/headless hosts without a cost provider.
    #[default]
    Unrestricted = 0,
    Unknown = 1,
    Restricted = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct GroupFileSharingStatus {
    pub network_cost: NetworkCost,
    pub paused: bool,
    pub override_enabled: bool,
}

const OVERRIDE: u8 = 4;

/// Local restrictions apply on top of signed group permissions. No group event
/// is emitted when the device pauses assistance or changes source preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkAssistance {
    #[serde(default)]
    pub daily_limit_mib: u32,
    #[serde(default)]
    pub daily_extra_until: u64,
    pub enabled: bool,
    pub messages: bool,
    pub files: bool,
    #[serde(default)]
    pub metered_files: bool,
    /// Require an explicit group sharing declaration before serving cached attachments.
    #[serde(default)]
    pub sharers_only: bool,
    pub receive_messages: bool,
    pub receive_files: bool,
    pub receive_calls: bool,
}

impl Default for NetworkAssistance {
    fn default() -> Self {
        Self {
            daily_limit_mib: 0,
            daily_extra_until: 0,
            enabled: true,
            messages: true,
            files: true,
            metered_files: false,
            sharers_only: false,
            receive_messages: true,
            receive_files: true,
            receive_calls: true,
        }
    }
}

impl NetworkAssistance {
    fn restrictions(self) -> u8 {
        u8::from(!self.enabled)
            | (u8::from(!self.messages) << 1)
            | (u8::from(!self.files) << 2)
            | (u8::from(!self.receive_messages) << 3)
            | (u8::from(!self.receive_files) << 4)
            | (u8::from(!self.receive_calls) << 5)
            | (u8::from(self.metered_files) << 6)
            | (u8::from(self.sharers_only) << 7)
    }
    fn from_restrictions(bits: u8) -> Self {
        Self {
            daily_limit_mib: 0,
            daily_extra_until: 0,
            enabled: bits & 1 == 0,
            messages: bits & 2 == 0,
            files: bits & 4 == 0,
            metered_files: bits & 64 != 0,
            sharers_only: bits & 128 != 0,
            receive_messages: bits & 8 == 0,
            receive_files: bits & 16 == 0,
            receive_calls: bits & 32 == 0,
        }
    }
    pub fn shares_messages(self) -> bool {
        self.enabled && self.messages
    }
    pub fn shares_files(self) -> bool {
        self.enabled && self.files
    }
}

#[derive(Default)]
pub(super) struct GroupFileSharingPolicy(AtomicU8, AtomicU8);

impl GroupFileSharingPolicy {
    fn status(&self) -> GroupFileSharingStatus {
        let value = self.0.load(Ordering::Acquire);
        let network_cost = match value & !OVERRIDE {
            0 => NetworkCost::Unrestricted,
            2 => NetworkCost::Restricted,
            _ => NetworkCost::Unknown,
        };
        GroupFileSharingStatus {
            network_cost,
            override_enabled: value & OVERRIDE != 0,
            paused: network_cost != NetworkCost::Unrestricted && value & OVERRIDE == 0,
        }
    }

    fn observe(&self, cost: NetworkCost) -> bool {
        let mut old = self.0.load(Ordering::Acquire);
        while old & !OVERRIDE != cost as u8 {
            match self
                .0
                .compare_exchange_weak(old, cost as u8, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return true,
                Err(current) => old = current,
            }
        }
        false
    }

    fn override_until_change(&self, expected: NetworkCost, enabled: bool) -> bool {
        let mut old = self.0.load(Ordering::Acquire);
        while old & !OVERRIDE == expected as u8 {
            let next = expected as u8 | if enabled { OVERRIDE } else { 0 };
            match self
                .0
                .compare_exchange_weak(old, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return true,
                Err(current) => old = current,
            }
        }
        false
    }
}

impl Node {
    pub fn network_assistance(&self) -> NetworkAssistance {
        let mut policy =
            NetworkAssistance::from_restrictions(self.group_file_sharing.1.load(Ordering::Acquire));
        let until = self.assistance_activity.pause_until.load(Ordering::Acquire);
        let daily = self.assistance_activity.budget.status();
        policy.daily_limit_mib = daily.limit_mib;
        policy.daily_extra_until = daily.extra_until;
        if daily.exhausted || (until != 0 && until > now()) {
            policy.enabled = false;
        }
        policy
    }

    pub fn set_network_assistance(&self, policy: NetworkAssistance) {
        let bits = policy.restrictions();
        let changed = self
            .assistance_activity
            .budget
            .configure(policy.daily_limit_mib, policy.daily_extra_until);
        if self.group_file_sharing.1.swap(bits, Ordering::AcqRel) != bits || changed {
            self.refresh_assistance();
        }
    }

    pub fn group_file_sharing_status(&self) -> GroupFileSharingStatus {
        let mut status = self.group_file_sharing.status();
        let policy = self.network_assistance();
        status.paused = !policy.shares_files() || (status.paused && !policy.metered_files);
        status
    }

    /// Update this runtime's cost observation. A changed class expires overrides.
    pub fn set_network_cost(&self, cost: NetworkCost) {
        if self.group_file_sharing.observe(cost) {
            self.restrict_call_assistance();
            self.note_group_file_sharing_change();
        }
    }

    /// Session-local exception; stale cost observations cannot grant an exception.
    pub fn set_group_file_sharing_override(&self, expected: NetworkCost, enabled: bool) -> bool {
        if !self
            .group_file_sharing
            .override_until_change(expected, enabled)
        {
            return false;
        }
        self.note_group_file_sharing_change();
        true
    }

    fn note_group_file_sharing_change(&self) {
        let groups = self
            .channels
            .lock()
            .expect("channels lock not poisoned")
            .channel_ids();
        for group in groups {
            let _ = self.channel_changes.send(group);
        }
        self.note_ui_change();
    }

    pub(super) fn restricts_group_file_replica(
        &self,
        file: &ConversationId,
        peer: &PublicIdentity,
    ) -> Result<bool, crate::eventlog::LogError> {
        let paused = self.group_file_sharing_status().paused;
        if (!paused && !self.network_assistance().sharers_only) || self.certified_sibling(peer) {
            return Ok(false);
        }
        let member = peer.user_id();
        for (index, scope) in self.manifest_scopes(*file).enumerate() {
            if index >= 64 {
                return Ok(true);
            }
            let group = scope?.parent;
            let book = self.channels.lock().expect("channels lock");
            if book.state(&group).is_some() && (paused || !book.replica_declared(group, &member)) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_assistance_keeps_source_and_contribution_choices_independent() {
        for bits in 0..=u8::MAX {
            let policy = NetworkAssistance::from_restrictions(bits);
            assert_eq!(policy.restrictions(), bits);
            assert_eq!(policy.shares_files(), bits & 5 == 0);
            assert_eq!(policy.shares_messages(), bits & 3 == 0);
        }
    }

    #[test]
    fn network_cost_override_expires_on_change_and_rejects_stale_observation() {
        let policy = GroupFileSharingPolicy::default();
        assert!(!policy.status().paused);
        assert!(policy.observe(NetworkCost::Unknown));
        assert!(policy.status().paused);
        assert!(!policy.override_until_change(NetworkCost::Unrestricted, true));
        assert!(policy.override_until_change(NetworkCost::Unknown, true));
        assert!(!policy.status().paused);
        assert!(
            !policy.observe(NetworkCost::Unknown),
            "identical refresh retains the exception"
        );
        assert!(policy.observe(NetworkCost::Restricted));
        assert!(policy.status().paused);
        assert!(!policy.status().override_enabled);
        assert!(policy.override_until_change(NetworkCost::Restricted, true));
        assert!(policy.override_until_change(NetworkCost::Restricted, false));
        assert!(policy.status().paused);
        assert!(policy.observe(NetworkCost::Unrestricted));
        assert!(!policy.status().paused);
    }
}
