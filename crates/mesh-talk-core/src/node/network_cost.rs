//! Temporary transfer eligibility; never mutates signed sharing intent or retention.
use super::Node;
use crate::{eventlog::ConversationId, identity::device::PublicIdentity};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicU8, AtomicU64, Ordering},
};
use std::time::{SystemTime, UNIX_EPOCH};

/// One permanent owner and one strong lease per live send or relay.
/// Non-owning observers must not clone leases. The count is a momentary
/// UI sample only, never an admission or completion signal.
#[derive(Default)]
pub(super) struct UploadCounter(Arc<AtomicU64>);

impl UploadCounter {
    pub(super) fn begin(&self) -> Arc<AtomicU64> {
        self.0.clone()
    }
    fn bytes(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
    fn active(&self) -> usize {
        Arc::strong_count(&self.0) - 1
    }
}

#[derive(Serialize)]
pub struct ActiveUploads {
    pub history: usize,
    pub files: usize,
    pub calls: usize,
    pub mailbox: usize,
}

impl Activity {
    fn active(&self) -> ActiveUploads {
        ActiveUploads {
            history: self.history.active(),
            files: self.files.active(),
            calls: self.calls.active(),
            mailbox: self.mailbox.active(),
        }
    }
}

#[derive(Default)]
pub(super) struct Activity {
    pub history: UploadCounter,
    pub files: UploadCounter,
    pub calls: UploadCounter,
    pub mailbox: UploadCounter,
    pub grant: AtomicU64,
    pub held: AtomicU64,
    pause_until: AtomicU64,
    pause_changed: tokio::sync::Notify,
}

#[derive(Serialize)]
pub struct AssistanceStatus {
    pub active: ActiveUploads,
    pub history: u64,
    pub files: u64,
    pub calls: u64,
    pub mailbox: u64,
    pub grant: u64,
    pub held: u64,
    pub pause_until: u64,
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
        AssistanceStatus {
            active: a.active(),
            history: a.history.bytes(),
            files: a.files.bytes(),
            calls: a.calls.bytes(),
            mailbox: a.mailbox.bytes(),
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
        self.assistance_activity.pause_changed.notify_one();
        self.refresh_assistance();
    }

    pub async fn wait_assistance_pause_change(&self, until: u64) {
        let changed = self.assistance_activity.pause_changed.notified();
        if until == 0 {
            changed.await;
            return;
        }
        let remaining = std::time::Duration::from_secs(until.saturating_sub(now()));
        tokio::select! {
            _ = changed => return,
            _ = tokio::time::sleep(remaining) => {}
        }
        if self
            .assistance_activity
            .pause_until
            .compare_exchange(until, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.refresh_assistance();
        }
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
        if until != 0 && until > now() {
            policy.enabled = false;
        }
        policy
    }

    pub fn set_network_assistance(&self, policy: NetworkAssistance) {
        let bits = policy.restrictions();
        if self.group_file_sharing.1.swap(bits, Ordering::AcqRel) != bits {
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
    fn network_assistance_counts_open_sends_without_charging_cancelled_bytes() {
        let activity = Activity::default();
        let first = activity.files.begin();
        let second = activity.files.begin();
        assert_eq!(activity.active().files, 2);
        assert_eq!(activity.active().history, 0);
        first.fetch_add(32, Ordering::Relaxed);
        drop(first);
        assert_eq!(activity.active().files, 1);
        drop(second);
        assert_eq!(activity.active().files, 0);
        assert_eq!(activity.files.bytes(), 32);
    }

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
