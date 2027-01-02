//! Background-presence settings: the two non-autostart toggles that the Rust
//! close-handler and notification path read, plus their persistence.
//!
//! `launch_at_login` is intentionally NOT stored here — it is owned by
//! `tauri-plugin-autostart` (the source of truth is the OS launch-agent), so the
//! frontend reads/writes it through the plugin's own enable/disable/is-enabled.

pub(crate) mod appearance;
mod shared;
mod startup;

use crate::config_store;
use crate::screenshot_shortcuts::ScreenshotShortcuts;
use crate::{commands::CommandError, runtime_admission::RuntimeAdmission};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// Existing documents retain their original alert behavior. Only a new
/// account document starts with the Mesh sound profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundProfile {
    #[default]
    Classic,
    Original,
    Quiet,
}

/// Account-local permission on this installation. Excluded from portable preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceRelay {
    #[default]
    Off,
    Auto,
    Always,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyLevel {
    #[default]
    Balanced,
    Private,
    Strict,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageSide {
    Left,
    #[default]
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageSpacing {
    #[default]
    Comfortable,
    Compact,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatTextSize {
    #[default]
    Standard,
    Large,
    Larger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceTool {
    Forum,
    Moments,
    Drive,
    Favorites,
}

/// Ordered shortcuts. Omitted tools remain available from the navigation menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct WorkspaceOrder(Vec<WorkspaceTool>);

impl Default for WorkspaceOrder {
    fn default() -> Self {
        use WorkspaceTool::*;
        Self(vec![Forum, Moments, Drive, Favorites])
    }
}

impl<'de> Deserialize<'de> for WorkspaceOrder {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let tools = Vec::<WorkspaceTool>::deserialize(deserializer)?;
        if tools
            .iter()
            .enumerate()
            .any(|(index, tool)| tools[..index].contains(tool))
        {
            return Err(serde::de::Error::custom("duplicate workspace shortcut"));
        }
        Ok(Self(tools))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceNavigation {
    #[default]
    Auto,
    Labels,
    Icons,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteAccessSchedule {
    pub enabled: bool,
    pub workday_start_minutes: u16,
    pub workday_end_minutes: u16,
    #[serde(default = "default_remote_access_schedule_days")]
    pub active_weekdays: [bool; 7],
}

fn default_remote_access_schedule_days() -> [bool; 7] {
    [false, true, true, true, true, true, false]
}

fn default_remote_access_wake_lead_minutes() -> u16 {
    5
}

impl Default for RemoteAccessSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            workday_start_minutes: 9 * 60,
            workday_end_minutes: 18 * 60,
            active_weekdays: default_remote_access_schedule_days(),
        }
    }
}

/// Account preferences on this device only. Excluded from shared settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OptionalFeatures {
    pub forum: bool,
    pub moments: bool,
    pub status: bool,
    pub drive: bool,
    pub drive_sharing: bool,
    pub remote_control: bool,
}
impl Default for OptionalFeatures {
    fn default() -> Self {
        Self {
            forum: true,
            moments: true,
            status: true,
            drive: true,
            drive_sharing: true,
            remote_control: false,
        }
    }
}
impl OptionalFeatures {
    pub(crate) fn policy(self) -> [(mesh_talk_core::node::OptionalFeature, bool); 5] {
        use mesh_talk_core::node::OptionalFeature::*;
        [
            (DriveSharing, self.drive && self.drive_sharing),
            (Drive, self.drive),
            (Forum, self.forum),
            (Moments, self.moments),
            (Status, self.status),
        ]
    }
}

/// The persisted, user-facing toggles (both default on: a messenger should keep
/// running in the background and tell you when something arrives).
///
/// This is a genuine self-describing JSON-at-rest format (`settings.json`, read via
/// `serde_json::from_str`), so per-field `#[serde(default)]` IS the right forward-compat
/// tool: a `settings.json` written by an OLDER build that lacks a field added LATER
/// still loads (the missing field falls back to its default) instead of failing the
/// whole parse and silently resetting every toggle. New fields MUST carry a
/// `#[serde(default = ...)]` (or a `Default`-backed `#[serde(default)]`) for this.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    /// Closing the window hides it to the tray instead of quitting.
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
    /// Show a native notification on incoming messages when the window isn't focused.
    #[serde(default = "default_true")]
    pub notifications: bool,
    /// Remembered default folder received files save into without re-prompting (a per-file
    /// "Save as…" override still exists). Empty = always prompt. New field, so it carries a
    /// `#[serde(default)]` for forward-compat with older `settings.json` (see struct docs).
    #[serde(default)]
    pub download_dir: String,
    /// "Stay signed in": on a successful login the password is saved to the OS keychain
    /// (see [`crate::session_store`]) and reused on the next launch to auto-unlock. Default
    /// on, since the user explicitly wants to skip re-entering their password. Carries a
    /// `#[serde(default = ...)]` for forward-compat with older `settings.json`.
    #[serde(default = "default_true")]
    pub stay_signed_in: bool,
    /// Installation-local policy for cold saved-session restoration on macOS.
    #[serde(default = "default_true")]
    pub startup_verification: bool,
    /// The username to auto-login on next launch (the keychain account to read). Only set
    /// while `stay_signed_in` and a successful login has happened; cleared on sign-out.
    #[serde(default)]
    pub last_user: Option<String>,
    /// Whole-day windows retain the legacy field. A custom sub-day window uses
    /// retention_seconds instead. Both zero means keep future history indefinitely.
    #[serde(default)]
    pub retention_days: u32,
    #[serde(default)]
    pub message_tone: std::sync::Arc<str>,
    #[serde(default = "default_true")]
    pub message_sound: bool,
    #[serde(default)]
    pub sound_profile: SoundProfile,
    #[serde(default)]
    pub send_sound: bool,
    #[serde(default)]
    pub save_sound: bool,
    #[serde(default)]
    pub conversation_expiry: Arc<std::collections::BTreeMap<String, u64>>,
    #[serde(default)]
    pub hidden_through_ms: u64,
    #[serde(default)]
    pub retention_seconds: u32,
    /// Direct calls and group voice are available unless the account has disabled them.
    #[serde(default = "default_true")]
    pub calls_enabled: bool,
    #[serde(default)]
    pub optional_features: OptionalFeatures,
    /// Hold a system keep-awake lease while a remote-access grant is active.
    #[serde(default = "default_true")]
    pub keep_awake_remote_access: bool,
    /// Restrict remote access to local scheduled hours on this host.
    #[serde(default)]
    pub remote_access_schedule: RemoteAccessSchedule,
    /// Arm a best-effort host wake timer before the next allowed remote window.
    #[serde(default)]
    pub remote_access_wake_enabled: bool,
    /// Minutes before the next window start to request host wake.
    #[serde(default = "default_remote_access_wake_lead_minutes")]
    pub remote_access_wake_lead_minutes: u16,
    #[serde(default)]
    pub voice_relay: VoiceRelay,
    /// Negotiate Opus in distributed calls on this installation.
    #[serde(default = "default_true")]
    pub group_voice_opus: bool,
    #[serde(default)]
    pub assistance: mesh_talk_core::node::NetworkAssistance,
    #[serde(default)]
    pub peer_mailbox: mesh_talk_core::node::PeerMailboxPolicy,
    /// Whether this account uses discovered post-office relays. Defaults on for existing users.
    #[serde(default = "default_true")]
    pub post_office_enabled: bool,
    #[serde(default = "default_true")]
    pub post_office_send_enabled: bool,
    #[serde(default = "default_true")]
    pub post_office_receive_enabled: bool,
    #[serde(default)]
    pub physical_lan_only: bool,
    /// Installation-local override, applied at the next runtime startup.
    #[serde(default)]
    pub discovery_port: Option<std::num::NonZeroU16>,
    /// Share public presence with an opted-in post-office bridge. Defaults off.
    #[serde(default)]
    pub bridge_discovery_enabled: bool,
    /// Permit disclosure of this device's originating office. Independent opt-in.
    #[serde(default)]
    pub origin_sharing_enabled: bool,
    /// Preferred relay fingerprint. Other verified relays remain available for failover.
    #[serde(default)]
    pub bridge_hub_id: String,
    #[serde(default)]
    pub call_turn_office: String,
    #[serde(default)]
    pub alternate_turn_office: String,
    /// The incoming-call ringtone id (see frontend `lib/ringtones.ts`). A cosmetic UI
    /// preference; the backend only stores it. Defaults to the classic phone ring.
    #[serde(default = "default_ringtone")]
    pub ringtone: String,
    #[serde(default)]
    pub privacy_level: PrivacyLevel,
    #[serde(default = "default_true")]
    pub notification_preview: bool,
    #[serde(default)]
    pub muted_groups: Vec<String>,
    #[serde(default)]
    pub auto_lock_seconds: u32,
    #[serde(default)]
    pub lock_when_hidden: bool,
    #[serde(default)]
    pub confirm_sensitive_copy: bool,
    #[serde(default)]
    pub clipboard_clear_seconds: u32,
    #[serde(default)]
    pub chat_message_side: ChatMessageSide,
    #[serde(default)]
    pub chat_message_spacing: ChatMessageSpacing,
    #[serde(default)]
    pub chat_text_size: ChatTextSize,
    #[serde(default)]
    pub personal_chat_collapsed: bool,
    #[serde(default)]
    pub workspace_navigation: WorkspaceNavigation,
    #[serde(default = "default_true")]
    pub compact_split_navigation: bool,
    #[serde(default)]
    pub conversation_list_collapsed: bool,
    #[serde(default)]
    pub workspace_order: WorkspaceOrder,
    /// Capture bindings remain local to this account on this device.
    #[serde(default)]
    pub screenshot_shortcuts: ScreenshotShortcuts,
    /// Composer only. Absent follows the default, empty explicitly disables it.
    #[serde(default)]
    pub draft_translation_shortcut: Option<String>,
    #[serde(default)]
    pub speech_language: Option<String>,
    #[serde(default)]
    pub speech_auto_transcribe: bool,
    #[serde(default)]
    pub speech_shortcut: Option<String>,
}

/// The default ringtone id (the classic phone ring).
fn default_ringtone() -> String {
    "classic".to_string()
}

/// Default for both toggles (a messenger should run in the background and notify).
fn default_true() -> bool {
    true
}

fn apply_remote_wake_policy(settings: &AppSettings) {
    crate::power::configure_remote_wake(crate::power::RemoteWakeConfig {
        enabled: settings.remote_access_wake_enabled,
        start_minutes: settings.remote_access_schedule.workday_start_minutes,
        end_minutes: settings.remote_access_schedule.workday_end_minutes,
        active_weekdays: settings.remote_access_schedule.active_weekdays,
        lead_minutes: settings.remote_access_wake_lead_minutes,
    });
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            minimize_to_tray: true,
            notifications: true,
            download_dir: String::new(),
            stay_signed_in: true,
            startup_verification: true,
            last_user: None,
            retention_days: 0,
            message_tone: "relay".into(),
            sound_profile: SoundProfile::Original,
            send_sound: false,
            save_sound: false,
            message_sound: true,
            conversation_expiry: Default::default(),
            hidden_through_ms: 0,
            retention_seconds: 0,
            calls_enabled: true,
            optional_features: Default::default(),
            keep_awake_remote_access: true,
            remote_access_schedule: Default::default(),
            remote_access_wake_enabled: false,
            remote_access_wake_lead_minutes: default_remote_access_wake_lead_minutes(),
            voice_relay: VoiceRelay::Off,
            group_voice_opus: true,
            assistance: Default::default(),
            peer_mailbox: Default::default(),
            post_office_enabled: true,
            post_office_send_enabled: true,
            post_office_receive_enabled: true,
            physical_lan_only: false,
            discovery_port: None,
            bridge_discovery_enabled: false,
            origin_sharing_enabled: false,
            bridge_hub_id: String::new(),
            call_turn_office: String::new(),
            alternate_turn_office: String::new(),
            ringtone: default_ringtone(),
            privacy_level: PrivacyLevel::Balanced,
            notification_preview: true,
            muted_groups: Vec::new(),
            auto_lock_seconds: 0,
            lock_when_hidden: false,
            confirm_sensitive_copy: false,
            clipboard_clear_seconds: 0,
            chat_message_side: ChatMessageSide::default(),
            chat_message_spacing: ChatMessageSpacing::default(),
            chat_text_size: ChatTextSize::default(),
            personal_chat_collapsed: false,
            workspace_navigation: WorkspaceNavigation::default(),
            compact_split_navigation: true,
            conversation_list_collapsed: false,
            workspace_order: WorkspaceOrder::default(),
            screenshot_shortcuts: ScreenshotShortcuts::default(),
            draft_translation_shortcut: None,
            speech_language: None,
            speech_auto_transcribe: false,
            speech_shortcut: None,
        }
    }
}

/// Settings shared by the desktop installation, including auto-login bookkeeping.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct GlobalSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    update_channel: Option<crate::updates::UpdateChannel>,
    update_mode: UpdateMode,
    discovery_port: Option<std::num::NonZeroU16>,
    minimize_to_tray: bool,
    stay_signed_in: bool,
    startup_verification: bool,
    last_user: Option<String>,
}

impl Default for GlobalSettings {
    fn default() -> Self {
        Self {
            update_channel: None,
            update_mode: UpdateMode::default(),
            discovery_port: None,
            minimize_to_tray: true,
            stay_signed_in: true,
            startup_verification: true,
            last_user: None,
        }
    }
}

impl From<&AppSettings> for GlobalSettings {
    fn from(value: &AppSettings) -> Self {
        Self {
            update_channel: None,
            update_mode: UpdateMode::default(),
            discovery_port: value.discovery_port,
            minimize_to_tray: value.minimize_to_tray,
            stay_signed_in: value.stay_signed_in,
            startup_verification: value.startup_verification,
            last_user: value.last_user.clone(),
        }
    }
}

/// Settings that can reveal or affect the signed-in account's activity.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct AccountSettings {
    notifications: bool,
    download_dir: String,
    retention_days: u32,
    #[serde(default)]
    message_tone: std::sync::Arc<str>,
    message_sound: bool,
    #[serde(default)]
    sound_profile: SoundProfile,
    send_sound: bool,
    save_sound: bool,
    conversation_expiry: Arc<std::collections::BTreeMap<String, u64>>,
    hidden_through_ms: u64,
    retention_seconds: u32,
    calls_enabled: bool,
    optional_features: OptionalFeatures,
    #[serde(default = "default_true")]
    keep_awake_remote_access: bool,
    #[serde(default)]
    remote_access_schedule: RemoteAccessSchedule,
    #[serde(default)]
    remote_access_wake_enabled: bool,
    #[serde(default = "default_remote_access_wake_lead_minutes")]
    remote_access_wake_lead_minutes: u16,
    voice_relay: VoiceRelay,
    group_voice_opus: bool,
    assistance: mesh_talk_core::node::NetworkAssistance,
    peer_mailbox: mesh_talk_core::node::PeerMailboxPolicy,
    post_office_enabled: bool,
    post_office_send_enabled: bool,
    post_office_receive_enabled: bool,
    physical_lan_only: bool,
    bridge_discovery_enabled: bool,
    origin_sharing_enabled: bool,
    bridge_hub_id: String,
    call_turn_office: String,
    alternate_turn_office: String,
    ringtone: String,
    privacy_level: PrivacyLevel,
    notification_preview: bool,
    #[serde(default)]
    muted_groups: Vec<String>,
    auto_lock_seconds: u32,
    lock_when_hidden: bool,
    confirm_sensitive_copy: bool,
    clipboard_clear_seconds: u32,
    chat_message_side: ChatMessageSide,
    chat_message_spacing: ChatMessageSpacing,
    chat_text_size: ChatTextSize,
    personal_chat_collapsed: bool,
    workspace_navigation: WorkspaceNavigation,
    compact_split_navigation: bool,
    conversation_list_collapsed: bool,
    workspace_order: WorkspaceOrder,
    screenshot_shortcuts: ScreenshotShortcuts,
    #[serde(default)]
    draft_translation_shortcut: Option<String>,
    #[serde(default)]
    speech_language: Option<String>,
    #[serde(default)]
    speech_auto_transcribe: Option<bool>,
    #[serde(default)]
    speech_shortcut: Option<String>,
}

impl Default for AccountSettings {
    fn default() -> Self {
        Self::from(&AppSettings::default())
    }
}

impl From<&AppSettings> for AccountSettings {
    fn from(value: &AppSettings) -> Self {
        Self {
            notifications: value.notifications,
            download_dir: value.download_dir.clone(),
            retention_days: value.retention_days,
            message_tone: value.message_tone.clone(),
            message_sound: value.message_sound,
            sound_profile: value.sound_profile,
            send_sound: value.send_sound,
            save_sound: value.save_sound,
            conversation_expiry: value.conversation_expiry.clone(),
            hidden_through_ms: value.hidden_through_ms,
            retention_seconds: value.retention_seconds,
            calls_enabled: value.calls_enabled,
            optional_features: value.optional_features,
            keep_awake_remote_access: value.keep_awake_remote_access,
            remote_access_schedule: value.remote_access_schedule,
            remote_access_wake_enabled: value.remote_access_wake_enabled,
            remote_access_wake_lead_minutes: value.remote_access_wake_lead_minutes,
            voice_relay: value.voice_relay,
            group_voice_opus: value.group_voice_opus,
            assistance: value.assistance,
            peer_mailbox: value.peer_mailbox.clone(),
            post_office_enabled: value.post_office_enabled,
            post_office_send_enabled: value.post_office_send_enabled,
            post_office_receive_enabled: value.post_office_receive_enabled,
            physical_lan_only: value.physical_lan_only,
            bridge_discovery_enabled: value.bridge_discovery_enabled,
            origin_sharing_enabled: value.origin_sharing_enabled,
            bridge_hub_id: value.bridge_hub_id.clone(),
            call_turn_office: value.call_turn_office.clone(),
            alternate_turn_office: value.alternate_turn_office.clone(),
            ringtone: value.ringtone.clone(),
            privacy_level: value.privacy_level,
            notification_preview: value.notification_preview,
            muted_groups: value.muted_groups.clone(),
            auto_lock_seconds: value.auto_lock_seconds,
            lock_when_hidden: value.lock_when_hidden,
            confirm_sensitive_copy: value.confirm_sensitive_copy,
            clipboard_clear_seconds: value.clipboard_clear_seconds,
            chat_message_side: value.chat_message_side,
            chat_message_spacing: value.chat_message_spacing,
            chat_text_size: value.chat_text_size,
            personal_chat_collapsed: value.personal_chat_collapsed,
            workspace_navigation: value.workspace_navigation,
            compact_split_navigation: value.compact_split_navigation,
            conversation_list_collapsed: value.conversation_list_collapsed,
            workspace_order: value.workspace_order.clone(),
            screenshot_shortcuts: value.screenshot_shortcuts.clone(),
            draft_translation_shortcut: value.draft_translation_shortcut.clone(),
            speech_language: value.speech_language.clone(),
            speech_auto_transcribe: Some(value.speech_auto_transcribe),
            speech_shortcut: value.speech_shortcut.clone(),
        }
    }
}

impl AccountSettings {
    fn with_global(&self, global: &GlobalSettings) -> AppSettings {
        AppSettings {
            minimize_to_tray: global.minimize_to_tray,
            notifications: self.notifications,
            download_dir: self.download_dir.clone(),
            stay_signed_in: global.stay_signed_in,
            startup_verification: global.startup_verification,
            last_user: global.last_user.clone(),
            retention_days: self.retention_days,
            message_tone: self.message_tone.clone(),
            message_sound: self.message_sound,
            sound_profile: self.sound_profile,
            send_sound: self.send_sound,
            save_sound: self.save_sound,
            conversation_expiry: self.conversation_expiry.clone(),
            hidden_through_ms: self.hidden_through_ms,
            retention_seconds: self.retention_seconds,
            calls_enabled: self.calls_enabled,
            optional_features: self.optional_features,
            keep_awake_remote_access: self.keep_awake_remote_access,
            remote_access_schedule: self.remote_access_schedule,
            remote_access_wake_enabled: self.remote_access_wake_enabled,
            remote_access_wake_lead_minutes: self.remote_access_wake_lead_minutes,
            voice_relay: self.voice_relay,
            group_voice_opus: self.group_voice_opus,
            assistance: self.assistance,
            peer_mailbox: self.peer_mailbox.clone(),
            post_office_enabled: self.post_office_enabled,
            post_office_send_enabled: self.post_office_send_enabled,
            post_office_receive_enabled: self.post_office_receive_enabled,
            physical_lan_only: self.physical_lan_only,
            discovery_port: global.discovery_port,
            bridge_discovery_enabled: self.bridge_discovery_enabled,
            origin_sharing_enabled: self.origin_sharing_enabled,
            bridge_hub_id: self.bridge_hub_id.clone(),
            call_turn_office: self.call_turn_office.clone(),
            alternate_turn_office: self.alternate_turn_office.clone(),
            ringtone: self.ringtone.clone(),
            privacy_level: self.privacy_level,
            notification_preview: self.notification_preview,
            muted_groups: self.muted_groups.clone(),
            auto_lock_seconds: self.auto_lock_seconds,
            lock_when_hidden: self.lock_when_hidden,
            confirm_sensitive_copy: self.confirm_sensitive_copy,
            clipboard_clear_seconds: self.clipboard_clear_seconds,
            chat_message_side: self.chat_message_side,
            chat_message_spacing: self.chat_message_spacing,
            chat_text_size: self.chat_text_size,
            personal_chat_collapsed: self.personal_chat_collapsed,
            workspace_navigation: self.workspace_navigation,
            compact_split_navigation: self.compact_split_navigation,
            conversation_list_collapsed: self.conversation_list_collapsed,
            workspace_order: self.workspace_order.clone(),
            screenshot_shortcuts: self.screenshot_shortcuts.clone(),
            speech_language: self.speech_language.clone(),
            // Only a legacy profile lacks the independent transcription preference.
            speech_auto_transcribe: self
                .speech_auto_transcribe
                .unwrap_or_else(|| self.speech_language.as_ref().is_some_and(|v| !v.is_empty())),
            speech_shortcut: self.speech_shortcut.clone(),
            // Older versions accepted Redo. Disable that assignment on load
            // instead of rejecting the account or an unrelated settings edit.
            draft_translation_shortcut: self.draft_translation_shortcut.clone().map(|key| {
                if draft_uses_redo(&key) {
                    String::new()
                } else {
                    key
                }
            }),
        }
    }
}

fn draft_uses_redo(key: &str) -> bool {
    matches!(key, "Control+KeyY" | "CommandOrControl+KeyY")
}

impl AppSettings {
    pub fn with_privacy_level(mut self, level: PrivacyLevel) -> Self {
        self.privacy_level = level;
        match level {
            PrivacyLevel::Balanced => {
                self.notification_preview = true;
                self.auto_lock_seconds = 0;
                self.lock_when_hidden = false;
                self.confirm_sensitive_copy = false;
                self.clipboard_clear_seconds = 0;
            }
            PrivacyLevel::Private => {
                self.notification_preview = false;
                self.auto_lock_seconds = 600;
                self.lock_when_hidden = false;
                self.confirm_sensitive_copy = false;
                self.clipboard_clear_seconds = 60;
            }
            PrivacyLevel::Strict => {
                self.notification_preview = false;
                self.auto_lock_seconds = 60;
                self.lock_when_hidden = true;
                self.confirm_sensitive_copy = true;
                self.clipboard_clear_seconds = 30;
            }
            PrivacyLevel::Custom => {}
        }
        self
    }
}

impl AppSettings {
    fn window_ms(&self) -> u64 {
        if self.retention_seconds > 0 {
            u64::from(self.retention_seconds) * 1000
        } else {
            u64::from(self.retention_days) * 86_400_000
        }
    }
    fn relaxes(&self, old: &Self) -> bool {
        old.window_ms() != 0 && (self.window_ms() == 0 || self.window_ms() > old.window_ms())
    }
    // prune_older_than uses an exclusive upper bound.
    fn prune_cutoff(&self) -> Option<u64> {
        let window = self.window_ms();
        if window == 0 && self.hidden_through_ms == 0 {
            return None;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let rolling = if window == 0 {
            0
        } else {
            now.saturating_sub(window)
        };
        Some(self.hidden_through_ms.max(rolling).saturating_add(1))
    }
    pub(crate) fn install_local_policy(&self, node: &mesh_talk_core::node::Node) {
        for (feature, enabled) in self.optional_features.policy() {
            node.set_optional_feature(feature, enabled);
        }
        node.set_local_history_policy(self.window_ms(), self.hidden_through_ms);
    }
    fn validate_local(&self) -> Result<(), CommandError> {
        if let Some(key) = self
            .draft_translation_shortcut
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            if draft_uses_redo(key) {
                return Err(CommandError::InvalidInput("reserved draft shortcut".into()));
            }
            self.screenshot_shortcuts.validate_local_binding(key)?;
        }
        if let Some(language) = &self.speech_language
            && !matches!(
                language.as_str(),
                "" | "system"
                    | "zh-CN"
                    | "en-US"
                    | "zh-HK"
                    | "zh-TW"
                    | "fr-FR"
                    | "de-DE"
                    | "es-ES"
                    | "pt-BR"
                    | "ja-JP"
                    | "ko-KR"
            )
        {
            return Err(CommandError::InvalidInput(
                "unsupported speech locale".into(),
            ));
        }
        if let Some(key) = self
            .speech_shortcut
            .as_deref()
            .filter(|key| !key.is_empty())
        {
            if draft_uses_redo(key)
                || key
                    == self
                        .draft_translation_shortcut
                        .as_deref()
                        .unwrap_or("CommandOrControl+Shift+KeyL")
            {
                return Err(CommandError::InvalidInput(
                    "reserved speech shortcut".into(),
                ));
            }
            self.screenshot_shortcuts.validate_local_binding(key)?;
        }
        let valid_tone = matches!(
            self.message_tone.as_ref(),
            "" | "drop" | "wood" | "glass" | "bloom" | "pulse" | "relay" | "felt" | "prism"
        ) || ["data:audio/mpeg;base64,", "data:audio/wav;base64,"]
            .iter()
            .any(|prefix| {
                self.message_tone.strip_prefix(prefix).is_some_and(|data| {
                    !data.is_empty()
                        && data.len() <= 699_052
                        && data.len().is_multiple_of(4)
                        && data
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
                })
            });
        let valid_expiry = self.conversation_expiry.len() <= 4096 && self.conversation_expiry.iter().all(|(key, duration)| {
            key.len() <= 256 && !key.chars().any(char::is_control)
                && matches!(key.split_once(':'), Some(("account" | "channel", id)) if !id.is_empty())
                && matches!(duration, 60_000 | 300_000 | 3_600_000 | 86_400_000)
        });
        if !valid_tone
            || !valid_expiry
            || self.remote_access_wake_lead_minutes > 180
            || (self.retention_seconds > 0 && self.retention_days > 0)
        {
            return Err(CommandError::InvalidInput(
                "Invalid local chat preferences".into(),
            ));
        }
        Ok(())
    }
}

struct AppliedSettings {
    revision: u64,
    lease: crate::state::SessionLease,
    account: String,
    node: std::sync::Weak<mesh_talk_core::node::Node>,
}

#[derive(Default)]
struct SettingsRuntime {
    applied: Option<AppliedSettings>,
    revision: u64,
    global: GlobalSettings,
    owner: Option<String>,
    current: AppSettings,
    #[cfg(any(test, target_os = "macos", target_os = "windows"))]
    remote_capture_policy: tokio::sync::watch::Sender<()>,
}

impl SettingsRuntime {
    fn replace_current(&mut self, next: AppSettings) {
        #[cfg(any(test, target_os = "macos", target_os = "windows"))]
        let changed = self.current.remote_access_schedule != next.remote_access_schedule
            || self.current.keep_awake_remote_access != next.keep_awake_remote_access;
        self.current = next;
        #[cfg(any(test, target_os = "macos", target_os = "windows"))]
        if changed {
            self.remote_capture_policy.send_replace(());
        }
    }
}

/// The active account's effective settings and the installation-wide controls.
#[derive(Clone, Default)]
pub struct SettingsState(
    Arc<Mutex<SettingsRuntime>>,
    Arc<tokio::sync::Mutex<()>>,
    #[cfg(test)] Option<std::path::PathBuf>,
);

impl SettingsState {
    #[cfg(test)]
    pub(crate) fn isolated(path: std::path::PathBuf) -> Self {
        Self(
            Arc::new(Mutex::new(SettingsRuntime::default())),
            Arc::default(),
            Some(path),
        )
    }
    fn global_controls(&self, settings: &AppSettings) -> GlobalSettings {
        let global = &self.0.lock().unwrap().global;
        GlobalSettings {
            update_channel: global.update_channel,
            update_mode: global.update_mode,
            ..GlobalSettings::from(settings)
        }
    }

    fn global_path<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
    ) -> Result<std::path::PathBuf, CommandError> {
        #[cfg(test)]
        if let Some(path) = &self.2 {
            return Ok(path.clone());
        }
        config_store::config_path(app, SETTINGS_FILE)
            .ok_or_else(|| CommandError::Io("No settings directory".into()))
    }
    fn account_path(&self, owner: &str) -> Result<std::path::PathBuf, CommandError> {
        #[cfg(test)]
        let root = self
            .2
            .as_ref()
            .and_then(|path| path.parent())
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(crate::data_dir);
        #[cfg(not(test))]
        let root = crate::data_dir();
        config_store::account_path(&root, owner, SETTINGS_FILE)
            .ok_or_else(|| CommandError::Authorization("Invalid settings owner".into()))
    }

    fn snapshot(&self, owner: &str) -> Result<(u64, AppSettings), CommandError> {
        let inner = self.0.lock().unwrap();
        if inner.owner.as_deref() != Some(owner) {
            return Err(CommandError::Authorization(
                "settings owner mismatch".into(),
            ));
        }
        Ok((inner.revision, inner.current.clone()))
    }

    fn needs_application(
        &self,
        runtime: &mesh_talk_core::node::NodeRuntime,
        admission: &RuntimeAdmission,
    ) -> bool {
        let inner = self.0.lock().unwrap();
        !inner.applied.as_ref().is_some_and(|applied| {
            applied.revision == inner.revision
                && &applied.lease == admission.lease()
                && applied.account == runtime.account_id()
                && applied
                    .node
                    .upgrade()
                    .is_some_and(|node| Arc::ptr_eq(&node, &runtime.handle()))
        })
    }

    fn mark_applied(
        &self,
        runtime: &mesh_talk_core::node::NodeRuntime,
        admission: &RuntimeAdmission,
        revision: u64,
    ) -> Result<(), CommandError> {
        let mut inner = self.0.lock().unwrap();
        if inner.owner.as_deref() != Some(admission.lease().owner()) || inner.revision != revision {
            return Err(CommandError::Authorization("settings superseded".into()));
        }
        inner.applied = Some(AppliedSettings {
            revision,
            lease: admission.lease().clone(),
            account: runtime.account_id().to_owned(),
            node: Arc::downgrade(&runtime.handle()),
        });
        Ok(())
    }

    /// Hold the current revision through the synchronous destructive commit.
    fn commit_current<T>(
        &self,
        owner: &str,
        revision: u64,
        operation: impl FnOnce() -> Result<T, CommandError>,
    ) -> Result<T, CommandError> {
        let inner = self.0.lock().unwrap();
        if inner.owner.as_deref() != Some(owner) || inner.revision != revision {
            return Err(CommandError::Authorization("settings superseded".into()));
        }
        operation()
    }

    pub(crate) fn app_lock_policy(&self) -> crate::app_lock::AppLockPolicy {
        crate::app_lock::AppLockPolicy::from(&self.0.lock().unwrap().current)
    }

    pub fn get(&self) -> AppSettings {
        self.0.lock().unwrap().current.clone()
    }
    #[cfg(test)]
    pub(crate) fn active_retention(&self) -> Option<(String, u32)> {
        let inner = self.0.lock().unwrap();
        inner
            .owner
            .as_ref()
            .map(|owner| (owner.clone(), inner.current.retention_days))
    }
    pub fn set(&self, value: AppSettings) {
        apply_remote_wake_policy(&value);
        let mut inner = self.0.lock().unwrap();
        inner.revision += 1;
        inner.global = GlobalSettings {
            update_channel: inner.global.update_channel,
            update_mode: inner.global.update_mode,
            ..GlobalSettings::from(&value)
        };
        inner.owner = None;
        inner.replace_current(value);
    }

    /// A failed settings load retires only the login that requested it. This
    /// prevents an account with unreadable privacy settings from starting.
    pub(crate) async fn activate_session(
        &self,
        app: &crate::state::AppState,
        lease: &crate::state::SessionLease,
    ) -> Result<(), CommandError> {
        let state = self.clone();
        let session = app.session().clone();
        let lease = lease.clone();
        tokio::task::spawn_blocking(move || {
            let activation = session
                .matching(&lease, |info| {
                    state.activate(lease.owner()).map_err(|error| {
                        state.deactivate();
                        (info.token.clone(), error)
                    })
                })
                .map_err(CommandError::Authorization)?;
            activation.map_err(|(token, error)| {
                let _ = session.logout(&token);
                error
            })
        })
        .await
        .map_err(|_| CommandError::Internal("Settings activation worker stopped".into()))?
    }

    pub(crate) fn activate(&self, owner: &str) -> Result<(), CommandError> {
        self.activate_at(owner, &self.account_path(owner)?)
    }

    fn activate_at(&self, owner: &str, path: &std::path::Path) -> Result<(), CommandError> {
        let account: AccountSettings = config_store::read_account(path)?;
        let mut inner = self.0.lock().unwrap();
        inner.revision += 1;
        let loaded = account.with_global(&inner.global);
        loaded.validate_local()?;
        apply_remote_wake_policy(&loaded);
        inner.replace_current(loaded);
        inner.owner = Some(owner.to_owned());
        Ok(())
    }

    pub(crate) fn deactivate(&self) {
        apply_remote_wake_policy(&AppSettings::default());
        let mut inner = self.0.lock().unwrap();
        inner.revision += 1;
        inner.owner = None;
        let settings = AccountSettings::default().with_global(&inner.global);
        inner.replace_current(settings);
    }

    pub(crate) fn get_for_owner(&self, owner: &str) -> Result<AppSettings, CommandError> {
        let inner = self.0.lock().unwrap();
        if inner.owner.as_deref() != Some(owner) {
            return Err(CommandError::Authorization(
                "settings owner mismatch".into(),
            ));
        }
        Ok(inner.current.clone())
    }

    #[cfg(any(test, target_os = "macos", target_os = "windows"))]
    pub(crate) fn remote_capture_policy(
        &self,
        owner: &str,
    ) -> Result<(RemoteAccessSchedule, bool, tokio::sync::watch::Receiver<()>), CommandError> {
        let inner = self.0.lock().unwrap();
        if inner.owner.as_deref() != Some(owner) {
            return Err(CommandError::Authorization(
                "settings owner mismatch".into(),
            ));
        }
        Ok((
            inner.current.remote_access_schedule,
            inner.current.keep_awake_remote_access,
            inner.remote_capture_policy.subscribe(),
        ))
    }

    fn update_for_owner(
        &self,
        owner: &str,
        settings: AppSettings,
    ) -> Result<GlobalSettings, CommandError> {
        let mut inner = self.0.lock().unwrap();
        if inner.owner.as_deref() != Some(owner) {
            return Err(CommandError::Authorization(
                "settings owner mismatch".into(),
            ));
        }
        inner.revision += 1;
        inner.global.discovery_port = settings.discovery_port;
        inner.global.minimize_to_tray = settings.minimize_to_tray;
        inner.global.stay_signed_in = settings.stay_signed_in;
        inner.global.startup_verification = settings.startup_verification;
        inner.global.last_user = settings.last_user.clone();
        let next = AccountSettings::from(&settings).with_global(&inner.global);
        inner.replace_current(next);
        apply_remote_wake_policy(&inner.current);
        Ok(inner.global.clone())
    }

    fn commit_discovery_port(
        &self,
        owner: &str,
        revision: u64,
        port: Option<std::num::NonZeroU16>,
        path: impl FnOnce() -> Option<std::path::PathBuf>,
    ) -> Result<(), CommandError> {
        let mut inner = self.0.lock().unwrap();
        if inner.owner.as_deref() != Some(owner) || inner.revision != revision {
            return Err(CommandError::Authorization("settings superseded".into()));
        }
        if inner.global.discovery_port == port {
            return Ok(());
        }
        let path = path().ok_or_else(|| CommandError::Io("No settings directory".into()))?;
        let mut global = inner.global.clone();
        global.discovery_port = port;
        config_store::write_account(&path, &global)?;
        inner.global = global;
        inner.current.discovery_port = port;
        inner.revision += 1;
        Ok(())
    }

    fn update_without_owner(&self, settings: AppSettings) -> Result<GlobalSettings, CommandError> {
        let mut inner = self.0.lock().unwrap();
        if inner.owner.is_some() {
            return Err(CommandError::Authorization(
                "settings owner required".into(),
            ));
        }
        inner.revision += 1;
        inner.global.minimize_to_tray = settings.minimize_to_tray;
        inner.global.stay_signed_in = settings.stay_signed_in;
        inner.global.startup_verification = settings.startup_verification;
        inner.global.last_user = settings.last_user;
        let settings = AccountSettings::default().with_global(&inner.global);
        inner.replace_current(settings);
        apply_remote_wake_policy(&inner.current);
        Ok(inner.global.clone())
    }
}

/// The persistence file for the two toggles, under the app config dir.
const SETTINGS_FILE: &str = "settings.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UpdateMode {
    Manual,
    Check,
    #[default]
    Download,
}

#[tauri::command]
pub(crate) async fn update_mode_preference<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: tauri::State<'_, SettingsState>,
    mode: Option<UpdateMode>,
) -> Result<Option<UpdateMode>, CommandError> {
    if !crate::updates::native::available() {
        return Ok(None);
    }
    let state = state.inner().clone();
    let path = state.global_path(&app)?;
    let save = state.1.clone().lock_owned().await;
    tokio::task::spawn_blocking(move || {
        let _save = save;
        state.mode_preference(&path, mode).map(Some)
    })
    .await
    .map_err(|_| CommandError::Internal("Update preference worker stopped".into()))?
}

/// An explicit selection replaces the installation choice. A legacy channel
/// initializes it only once, so replaying an interrupted import is harmless.
#[tauri::command]
pub(crate) async fn update_channel_preference<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: tauri::State<'_, SettingsState>,
    channel: Option<crate::updates::UpdateChannel>,
    legacy: Option<crate::updates::UpdateChannel>,
) -> Result<crate::updates::UpdateChannel, CommandError> {
    let state = state.inner().clone();
    let path = state.global_path(&app)?;
    let save = state.1.clone().lock_owned().await;
    tokio::task::spawn_blocking(move || {
        let _save = save;
        state.channel_preference(&path, channel, legacy)
    })
    .await
    .map_err(|_| CommandError::Internal("Update channel worker stopped".into()))?
}

impl SettingsState {
    fn mode_preference(
        &self,
        path: &std::path::Path,
        mode: Option<UpdateMode>,
    ) -> Result<UpdateMode, CommandError> {
        let mut inner = self.0.lock().unwrap();
        if let Some(mode) = mode
            && mode != inner.global.update_mode
        {
            let mut global = inner.global.clone();
            global.update_mode = mode;
            config_store::prepare_account_write(path, &global)?.commit_durable()?;
            inner.global = global;
        }
        Ok(inner.global.update_mode)
    }

    fn channel_preference(
        &self,
        path: &std::path::Path,
        channel: Option<crate::updates::UpdateChannel>,
        legacy: Option<crate::updates::UpdateChannel>,
    ) -> Result<crate::updates::UpdateChannel, CommandError> {
        let mut inner = self.0.lock().unwrap();
        let selected = channel.or(inner.global.update_channel).or(legacy);
        if selected != inner.global.update_channel {
            let mut global = inner.global.clone();
            global.update_channel = selected;
            config_store::prepare_account_write(path, &global)?.commit_durable()?;
            inner.global = global;
        }
        Ok(selected.unwrap_or_default())
    }
}

/// Load installation controls before window and automatic-login setup.
pub fn load_into_state<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &SettingsState,
) -> Result<(), CommandError> {
    let path = state.global_path(app)?;
    let global: GlobalSettings = config_store::read_account(&path)?;
    if config_store::archive_legacy_settings_at(&path)
        .map_err(|error| CommandError::Io(error.to_string()))?
    {
        config_store::write_account(&path, &global)?;
    }
    let mut inner = state.0.lock().unwrap();
    inner.current = AccountSettings::default().with_global(&global);
    inner.global = global;
    Ok(())
}

/// Persist `last_user` (the keychain account to auto-login next launch) into the
/// managed state and to disk, preserving every other setting. Called by the login
/// path so a successful sign-in records who to auto-unlock next time. Best-effort.
pub fn record_last_user<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &SettingsState,
    last_user: Option<String>,
) -> bool {
    let mut inner = state.0.lock().unwrap();
    inner.global.last_user = last_user.clone();
    inner.current.last_user = last_user;
    #[cfg(test)]
    let path = state
        .2
        .clone()
        .or_else(|| config_store::config_path(app, SETTINGS_FILE));
    #[cfg(not(test))]
    let path = config_store::config_path(app, SETTINGS_FILE);
    let Some(path) = path else {
        log::warn!("No config directory: saved-login metadata not persisted");
        return false;
    };
    if let Err(error) = config_store::write_account(&path, &inner.global) {
        log::warn!("Failed to persist saved-login metadata: {error}");
        return false;
    }
    true
}

/// Read the current two non-autostart toggles. (Launch-at-login is queried via
/// the autostart plugin's `is_enabled` on the frontend.)
#[tauri::command]
pub async fn get_app_settings(
    app: tauri::State<'_, crate::state::AppState>,
    state: tauri::State<'_, SettingsState>,
    node_state: tauri::State<'_, crate::chat_commands::NodeState>,
    owner: Option<String>,
    expected_account: Option<String>,
) -> Result<AppSettings, CommandError> {
    match owner {
        Some(owner) if expected_account.is_none() => {
            config_store::with_account(&app, &owner, SETTINGS_FILE, |_| {
                state.get_for_owner(&owner).map(redact_login_owner)
            })
        }
        Some(owner) => {
            RuntimeAdmission::capture(&app, &node_state, &owner)?
                .with_runtime(|runtime| {
                    require_settings_account(runtime, expected_account.as_deref())?;
                    state.get_for_owner(&owner).map(redact_login_owner)
                })
                .await
        }
        None => {
            if app.session().capture().is_ok() {
                return Err(CommandError::Authorization(
                    "settings owner required".into(),
                ));
            }
            Ok(redact_login_owner(
                AccountSettings::default().with_global(&state.0.lock().unwrap().global),
            ))
        }
    }
}

fn redact_login_owner(mut settings: AppSettings) -> AppSettings {
    settings.last_user = None;
    settings
}

fn preserve_login_bookkeeping(
    mut settings: AppSettings,
    previous: &AppSettings,
) -> (AppSettings, Option<String>) {
    // Policy transitions have their own credential transaction.
    settings.startup_verification = previous.startup_verification;
    let clear_user = if previous.stay_signed_in && !settings.stay_signed_in {
        previous.last_user.clone()
    } else {
        None
    };
    // The frontend never chooses which saved credential the backend will use.
    settings.last_user = if previous.stay_signed_in && !settings.stay_signed_in {
        None
    } else {
        previous.last_user.clone()
    };
    (settings, clear_user)
}

/// Apply relay policy only while its originating session and persisted revision
/// still authorize each commit, including after the asynchronous privacy gate.
async fn apply_relay_settings(
    runtime: &mesh_talk_core::node::NodeRuntime,
    admission: &RuntimeAdmission,
    state: &SettingsState,
    owner: &str,
    revision: u64,
    settings: &AppSettings,
) -> Result<(), CommandError> {
    let node = runtime.handle();
    state.commit_current(owner, revision, || {
        settings.install_local_policy(&node);
        Ok(())
    })?;
    node.set_physical_lan_only_if(settings.physical_lan_only, |commit| {
        admission.authorize_io(runtime, &mut || {
            state
                .commit_current(owner, revision, || Ok(commit()))
                .map_err(|error| {
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, error.to_string())
                })?
        })
    })
    .await
    .map_err(|error| CommandError::Authorization(error.to_string()))?;
    node.set_origin_sharing_enabled_if(settings.origin_sharing_enabled, |commit| {
        admission.authorize_io(runtime, &mut || {
            state
                .commit_current(owner, revision, || Ok(commit()))
                .map_err(|error| {
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, error.to_string())
                })?
        })
    })
    .await
    .map_err(|error| CommandError::Authorization(error.to_string()))?;
    admission.checked(runtime, || {
        state.commit_current(owner, revision, || {
            node.set_post_office_permissions(
                settings.post_office_send_enabled,
                settings.post_office_receive_enabled,
            );
            node.set_post_office_enabled(settings.post_office_enabled);
            node.set_bridge_hub_id(
                (!settings.bridge_hub_id.is_empty()).then_some(settings.bridge_hub_id.as_str()),
            )
            .map_err(|error| CommandError::InvalidInput(error.into()))?;
            node.set_network_assistance(settings.assistance);
            node.set_peer_mailbox(settings.peer_mailbox.clone());
            node.set_member_media_policy(
                settings.voice_relay != VoiceRelay::Off,
                settings.voice_relay == VoiceRelay::Auto,
            );
            node.set_relay_calls_enabled(settings.calls_enabled);
            node.set_bridge_discovery_enabled(settings.bridge_discovery_enabled);
            Ok(())
        })
    })?;
    Ok(())
}

/// Install the saved disclosure setting on the still-private runtime. Publishing
/// it first lets another command open a channel under the startup default.
pub(crate) async fn prepare_origin_for_publication(
    node: &mesh_talk_core::node::Node,
    authority: &crate::chat_commands::RuntimeAuthority,
    app: &crate::state::AppState,
    state: &SettingsState,
) -> Result<(), CommandError> {
    let owner = authority.lease.owner();
    let (revision, settings) = state.snapshot(owner)?;
    if node.origin_sharing_enabled() == settings.origin_sharing_enabled {
        return Ok(());
    }
    let lock_revision = app.app_lock().authorization_revision()?;
    node.set_origin_sharing_enabled_if(settings.origin_sharing_enabled, |commit| {
        authority
            .current(|_| {
                app.app_lock().with_unchanged_revision(lock_revision, || {
                    state.commit_current(owner, revision, || Ok(commit()))
                })
            })
            .map_err(std::io::Error::other)?
            .map_err(|error| {
                std::io::Error::new(std::io::ErrorKind::PermissionDenied, error.to_string())
            })?
    })
    .await
    .map_err(|error| CommandError::Authorization(error.to_string()))
}

/// Startup shares the same application serialization and commit authority as saves.
pub(crate) async fn apply_startup_settings(
    admission: RuntimeAdmission,
    state: SettingsState,
) -> Result<(), CommandError> {
    let owner = admission.lease().owner().to_owned();
    let (revision, settings) = state.snapshot(&owner)?;
    let serialization = state.1.clone().lock_owned().await;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let _serialization = serialization;
                apply_relay_settings(runtime, admission, &state, &owner, revision, &settings).await
            })
        })
        .await
}

/// Applications are serialized; each commit checks the latest persisted revision
/// under its originating runtime/session lease. Blocking prune owns that runtime.
async fn apply_running_settings(
    admission: RuntimeAdmission,
    state: SettingsState,
    owner: String,
    revision: u64,
    settings: AppSettings,
) -> Result<(), CommandError> {
    let serialization = state.1.clone().lock_owned().await;
    let prune_state = state.clone();
    let prune_owner = owner.clone();
    let prune_settings = settings.clone();
    let applied_state = state.clone();
    // The detached task owns both lifecycle and application serialization if the IPC is cancelled.
    let prune_admission = admission.clone();
    let (serialization, applied_node) = admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                apply_relay_settings(runtime, admission, &state, &owner, revision, &settings)
                    .await?;
                Ok((serialization, runtime.handle()))
            })
        })
        .await?;
    let Some(cutoff) = prune_settings.prune_cutoff() else {
        let _serialization = serialization;
        return prune_admission
            .with_runtime(|runtime| {
                if !Arc::ptr_eq(&applied_node, &runtime.handle()) {
                    return Err(CommandError::Authorization(
                        "settings runtime replaced".into(),
                    ));
                }
                applied_state.mark_applied(runtime, &prune_admission, revision)
            })
            .await;
    };
    prune_admission
        .blocking(move |runtime, admission| {
            let _serialization = serialization;
            if !Arc::ptr_eq(&applied_node, &runtime.handle()) {
                return Err(CommandError::Authorization(
                    "settings runtime replaced".into(),
                ));
            }
            prune_state.commit_current(&prune_owner, revision, || {
                runtime
                    .prune_older_than(cutoff)
                    .map(|_| ())
                    .map_err(CommandError::from)
            })?;
            applied_state.mark_applied(runtime, admission, revision)
        })
        .await
}

pub(crate) async fn prune_running_settings(
    app: &crate::state::AppState,
    node: &crate::chat_commands::NodeState,
    state: &SettingsState,
) {
    let Ok(admission) = RuntimeAdmission::capture_current(app, node) else {
        return;
    };
    let owner = admission.lease().owner().to_owned();
    let Ok((revision, settings)) = state.snapshot(&owner) else {
        return;
    };
    if settings.window_ms() == 0 {
        return;
    }
    let Some(cutoff) = settings.prune_cutoff() else {
        return;
    };
    let state = state.clone();
    let _ = admission
        .blocking(move |runtime, _| {
            state.commit_current(&owner, revision, || {
                runtime
                    .prune_older_than(cutoff)
                    .map(|_| ())
                    .map_err(CommandError::from)
            })
        })
        .await;
}

/// Project authenticated sibling preferences into the native settings owner. Remote
/// application bypasses the local publisher and retains local paths/credentials.
#[tauri::command]
pub async fn reconcile_account_settings(
    app_state: tauri::State<'_, crate::state::AppState>,
    state: tauri::State<'_, SettingsState>,
    node_state: tauri::State<'_, crate::chat_commands::NodeState>,
    owner: String,
    expected_account: String,
    seed_missing: bool,
) -> Result<AppSettings, CommandError> {
    let admission = RuntimeAdmission::capture(&app_state, &node_state, &owner)?;
    reconcile_shared_settings(
        &admission,
        &state,
        &owner,
        &expected_account,
        seed_missing,
        &crate::data_dir(),
    )
    .await
}

async fn reconcile_shared_settings(
    admission: &RuntimeAdmission,
    state: &SettingsState,
    owner: &str,
    expected_account: &str,
    seed_missing: bool,
    root: &std::path::Path,
) -> Result<AppSettings, CommandError> {
    let projected = admission
        .with_runtime(|runtime| {
            use mesh_talk_core::node::SyncCategory;
            if runtime.account_id() != expected_account {
                return Err(CommandError::Authorization(
                    "Settings belong to another account".into(),
                ));
            }
            let node = runtime.handle();
            if !node.device_sync_policy().appearance {
                return if state.needs_application(runtime, admission) {
                    state.snapshot(owner).map(Some)
                } else {
                    Ok(None)
                };
            }
            let previous = state.get_for_owner(owner)?;
            if seed_missing {
                let records = node.account_preferences(SyncCategory::Appearance);
                for (key, value) in shared::values(&previous) {
                    if !records.iter().any(|record| record.key == key) {
                        node.set_account_preference_if_absent(
                            SyncCategory::Appearance,
                            key,
                            Some(value),
                        )?;
                    }
                }
            }
            let next = protect_imported_settings(
                &previous,
                shared::project(
                    &previous,
                    &node.account_preferences(SyncCategory::Appearance),
                ),
            );
            if shared::changed(&previous, &next).is_empty() {
                return if state.needs_application(runtime, admission) {
                    state.snapshot(owner).map(Some)
                } else {
                    Ok(None)
                };
            }
            let path = config_store::account_path(root, owner, SETTINGS_FILE)
                .ok_or_else(|| CommandError::Authorization("Invalid settings owner".into()))?;
            config_store::write_account(&path, &AccountSettings::from(&next))?;
            state.update_for_owner(owner, next)?;
            state.snapshot(owner).map(Some)
        })
        .await?;
    if let Some((revision, settings)) = projected {
        apply_running_settings(
            admission.clone(),
            state.clone(),
            owner.to_owned(),
            revision,
            settings,
        )
        .await?;
    }
    admission
        .with_runtime(|_| state.get_for_owner(owner).map(redact_login_owner))
        .await
}

fn require_settings_account(
    runtime: &mesh_talk_core::node::NodeRuntime,
    expected: Option<&str>,
) -> Result<(), CommandError> {
    if expected != Some(runtime.account_id()) {
        return Err(CommandError::Authorization(
            "Settings belong to another account or account is not ready".into(),
        ));
    }
    Ok(())
}

fn normalize_settings(mut settings: AppSettings) -> Result<AppSettings, CommandError> {
    if !settings.optional_features.drive {
        settings.optional_features.drive_sharing = false;
    }
    settings.validate_local()?;
    settings.peer_mailbox.normalize();
    settings.screenshot_shortcuts.validate()?;
    if settings.muted_groups.len() > 4096
        || settings
            .muted_groups
            .iter()
            .any(|id| id.is_empty() || id.len() > 256 || id.chars().any(char::is_control))
    {
        return Err(CommandError::InvalidInput(
            "Invalid muted group list".into(),
        ));
    }
    settings.muted_groups.sort();
    settings.muted_groups.dedup();
    let level = settings.privacy_level;
    settings = settings.with_privacy_level(level);
    let hub = settings.bridge_hub_id.trim();
    if !hub.is_empty() && (hub.len() != 32 || !hub.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(CommandError::InvalidInput(
            "bridge hub ID must be a full 32-character hexadecimal fingerprint".into(),
        ));
    }
    settings.bridge_hub_id = hub.to_ascii_lowercase();
    for id in [
        &mut settings.call_turn_office,
        &mut settings.alternate_turn_office,
    ] {
        if !id.is_empty() && (id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err(CommandError::InvalidInput(
                "Invalid call relay fingerprint".into(),
            ));
        }
        id.make_ascii_lowercase();
    }
    if settings.call_turn_office.is_empty()
        || settings.call_turn_office == settings.alternate_turn_office
    {
        settings.alternate_turn_office.clear();
    }
    Ok(settings)
}

/// Linked preference records are not fresh local consent to relax protection.
/// Keep each existing protection while still importing stronger and routine values.
fn protect_imported_settings(previous: &AppSettings, mut next: AppSettings) -> AppSettings {
    next.optional_features = previous.optional_features;
    next.keep_awake_remote_access = previous.keep_awake_remote_access;
    next.remote_access_schedule = previous.remote_access_schedule;
    next.remote_access_wake_enabled = previous.remote_access_wake_enabled;
    next.remote_access_wake_lead_minutes = previous.remote_access_wake_lead_minutes;
    next.discovery_port = previous.discovery_port;
    next.voice_relay = previous.voice_relay;
    next.group_voice_opus = previous.group_voice_opus;
    next.speech_language.clone_from(&previous.speech_language);
    next.speech_auto_transcribe = previous.speech_auto_transcribe;
    next.speech_shortcut.clone_from(&previous.speech_shortcut);
    next.alternate_turn_office
        .clone_from(&previous.alternate_turn_office);
    next.call_turn_office.clone_from(&previous.call_turn_office);
    next.assistance = previous.assistance;
    next.peer_mailbox = previous.peer_mailbox.clone();
    let level = next.privacy_level;
    next = next.with_privacy_level(level);
    let longer_or_disabled = |old: u32, new: u32| old > 0 && (new == 0 || new > old);
    let mut preserved = false;
    macro_rules! keep {
        ($field:ident, $weaker:expr) => {
            if $weaker {
                next.$field = previous.$field;
                preserved = true;
            }
        };
    }
    keep!(
        notification_preview,
        !previous.notification_preview && next.notification_preview
    );
    keep!(
        auto_lock_seconds,
        longer_or_disabled(previous.auto_lock_seconds, next.auto_lock_seconds)
    );
    keep!(
        lock_when_hidden,
        previous.lock_when_hidden && !next.lock_when_hidden
    );
    keep!(
        confirm_sensitive_copy,
        previous.confirm_sensitive_copy && !next.confirm_sensitive_copy
    );
    keep!(
        clipboard_clear_seconds,
        longer_or_disabled(
            previous.clipboard_clear_seconds,
            next.clipboard_clear_seconds
        )
    );
    if next.relaxes(previous) {
        next.retention_days = previous.retention_days;
        next.retention_seconds = previous.retention_seconds;
        preserved = true;
    }
    next.hidden_through_ms = previous.hidden_through_ms;
    if preserved {
        next.privacy_level = PrivacyLevel::Custom;
    }
    next
}

fn requires_identity_verification(previous: &AppSettings, next: &AppSettings) -> bool {
    let longer_or_disabled = |old: u32, new: u32| old > 0 && (new == 0 || new > old);
    (!previous.stay_signed_in && next.stay_signed_in)
        || (!previous.notification_preview && next.notification_preview)
        || longer_or_disabled(previous.auto_lock_seconds, next.auto_lock_seconds)
        || (previous.lock_when_hidden && !next.lock_when_hidden)
        || (previous.confirm_sensitive_copy && !next.confirm_sensitive_copy)
        || longer_or_disabled(
            previous.clipboard_clear_seconds,
            next.clipboard_clear_seconds,
        )
        || next.relaxes(previous)
}

/// Reading controls affect only the renderer. Stage the account file without
/// holding session authority and keep any in-flight node policy revision valid.
async fn save_chat_reading(
    admission: RuntimeAdmission,
    state: SettingsState,
    patch: serde_json::Value,
    expected_account: Option<String>,
) -> Result<(), CommandError> {
    let serialization = state.1.clone().lock_owned().await;
    admission
        .blocking_at_commit(move |runtime, admission, lock_revision| {
            let _serialization = serialization;
            require_settings_account(runtime, expected_account.as_deref())?;
            let owner = admission.lease().owner();
            let (revision, previous) = state.snapshot(owner)?;
            let next = shared::patch(&previous, &patch)?;
            next.validate_local()?;
            if previous == next {
                return Ok(());
            }
            let file = config_store::prepare_account_write(
                &state.account_path(owner)?,
                &AccountSettings::from(&next),
            )?;
            admission.checked_at_lock_revision(runtime, lock_revision, || {
                let mut inner = state.0.lock().unwrap();
                if inner.owner.as_deref() != Some(owner) || inner.revision != revision {
                    return Err(CommandError::Authorization("settings superseded".into()));
                }
                file.commit()?;
                inner.current.chat_message_side = next.chat_message_side;
                inner.current.chat_message_spacing = next.chat_message_spacing;
                inner.current.chat_text_size = next.chat_text_size;
                inner.current.personal_chat_collapsed = next.personal_chat_collapsed;
                inner.current.workspace_navigation = next.workspace_navigation;
                inner.current.compact_split_navigation = next.compact_split_navigation;
                inner.current.conversation_list_collapsed = next.conversation_list_collapsed;
                inner.current.workspace_order = next.workspace_order;
                inner.current.conversation_expiry = next.conversation_expiry;
                inner.current.draft_translation_shortcut = next.draft_translation_shortcut;
                inner.current.speech_language = next.speech_language;
                inner.current.speech_auto_transcribe = next.speech_auto_transcribe;
                inner.current.speech_shortcut = next.speech_shortcut;
                inner.current.group_voice_opus = next.group_voice_opus;
                inner.current.message_sound = next.message_sound;
                inner.current.sound_profile = next.sound_profile;
                inner.current.send_sound = next.send_sound;
                inner.current.save_sound = next.save_sound;
                inner.current.message_tone = next.message_tone;
                Ok(())
            })
        })
        .await
}

/// Update the toggles and persist them. If "stay signed in" was just turned OFF,
/// immediately forget the saved keychain secret + `last_user` so the next launch
/// shows the login screen (the toggle is the user's control over the stored secret).
#[tauri::command]
pub async fn set_app_settings<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    app_state: tauri::State<'_, crate::state::AppState>,
    state: tauri::State<'_, SettingsState>,
    node_state: tauri::State<'_, crate::chat_commands::NodeState>,
    owner: Option<String>,
    settings: AppSettings,
    patch: Option<serde_json::Value>,
    expected_account: Option<String>,
    password: Option<String>,
) -> Result<(), CommandError> {
    if patch.as_ref().is_some_and(shared::chat_reading_patch) {
        let owner = owner
            .as_deref()
            .ok_or_else(|| CommandError::Authorization("settings owner required".into()))?;
        let admission = RuntimeAdmission::capture(&app_state, &node_state, owner)?;
        return save_chat_reading(
            admission,
            state.inner().clone(),
            patch.unwrap(),
            expected_account,
        )
        .await;
    }
    let previous = state.get();
    let proposed = match patch.as_ref() {
        Some(patch) => shared::patch(&previous, patch)?,
        None => settings.clone(),
    };
    if proposed.startup_verification != previous.startup_verification {
        return startup::change(
            app,
            app_state.inner().clone(),
            state.inner().clone(),
            owner,
            proposed,
            password,
        )
        .await;
    }
    let entry_generation = app_state.session().generation();
    let mut admission = owner
        .as_deref()
        .map(|owner| RuntimeAdmission::capture(&app_state, &node_state, owner))
        .transpose()?;
    // Serialize the comparison and durable save, but never hold a synchronous
    // settings/session guard while the operating system asks for verification.
    let _save = state.1.lock().await;
    let entry_revision = owner
        .as_deref()
        .map(|owner| state.snapshot(owner).map(|(revision, _)| revision))
        .transpose()?;
    if let Some(owner) = owner.as_deref() {
        let previous = state.get_for_owner(owner)?;
        let next = match patch.as_ref() {
            Some(patch) => shared::patch(&previous, patch)?,
            None => settings.clone(),
        };
        let next = normalize_settings(next)?;
        let port_changed = previous.discovery_port != next.discovery_port;
        let port_only = patch
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .is_some_and(|fields| fields.len() == 1 && fields.contains_key("discovery_port"));
        let reason = if port_changed {
            Some("change the Mesh Talk local discovery port")
        } else if requires_identity_verification(&previous, &next) {
            Some("change Mesh-Talk privacy protections")
        } else {
            None
        };
        if let Some(reason) = reason {
            let verified = admission
                .take()
                .unwrap()
                .verify_identity(password, reason)
                .await?;
            admission = Some(verified);
        }
        if port_only {
            return admission
                .as_ref()
                .unwrap()
                .with_runtime(|runtime| {
                    require_settings_account(runtime, expected_account.as_deref())?;
                    state.commit_discovery_port(
                        owner,
                        entry_revision.unwrap(),
                        next.discovery_port,
                        || {
                            #[cfg(test)]
                            if let Some(path) = &state.2 {
                                return Some(path.clone());
                            }
                            config_store::config_path(&app, SETTINGS_FILE)
                        },
                    )
                })
                .await;
        }
    }
    // Remembered credentials share authentication ordering with login, logout,
    // and native legacy-item migration. Ordinary cosmetic changes need no such
    // lease. Hold it from the preference commit until owned cleanup completes.
    let previous = match owner.as_deref() {
        Some(owner) => state.get_for_owner(owner)?,
        None => state.get(),
    };
    let next = match patch.as_ref() {
        Some(patch) => shared::patch(&previous, patch)?,
        None => settings.clone(),
    };
    let mut credential_auth = if normalize_settings(next)?.stay_signed_in != previous.stay_signed_in
    {
        Some(app_state.auth_operation.clone().lock_owned().await)
    } else {
        None
    };
    let mut credential_cleanup = None;
    // Installation controls remain usable during startup. They cannot write
    // account preference rows or normalize/change private account settings.
    if let Some(owner) = owner.as_deref()
        && expected_account.is_none()
        && patch.as_ref().is_some_and(shared::installation_patch)
    {
        let clear_user = config_store::with_account_lease(
            &app_state,
            admission.as_ref().unwrap().lease(),
            SETTINGS_FILE,
            |_| {
                admission.as_ref().unwrap().sensitive_commit(|| {
                    if state.snapshot(owner)?.0 != entry_revision.unwrap() {
                        return Err(CommandError::Authorization(
                            "settings superseded during verification".into(),
                        ));
                    }
                    let previous = state.get_for_owner(owner)?;
                    let settings = shared::patch(&previous, patch.as_ref().unwrap())?;
                    let (settings, clear_user) = preserve_login_bookkeeping(settings, &previous);
                    let global = state.global_controls(&settings);
                    if global != state.global_controls(&previous) {
                        config_store::write_account(&state.global_path(&app)?, &global)?;
                    }
                    state.update_for_owner(owner, settings)?;
                    Ok(clear_user)
                })
            },
        )?;
        if let Some(user) = clear_user {
            credential_cleanup = Some(crate::commands::spawn_saved_credential_cleanup(
                credential_auth
                    .take()
                    .expect("saved-login changes own auth ordering"),
                user,
            ));
        }
        drop(_save);
        if let Some(cleanup) = credential_cleanup {
            cleanup
                .await
                .map_err(|_| CommandError::Service("Saved-login cleanup worker stopped".into()))?;
        }
        return Ok(());
    }
    match owner.as_deref() {
        Some(owner) => {
            use tauri::Manager;
            let shortcuts = app.try_state::<crate::screenshot_shortcuts::ScreenshotShortcutState>();
            // OS accelerator APIs dispatch synchronously to the main thread. Never call
            // them while holding native session or installed-runtime guards.
            let _shortcut_operation = match shortcuts.as_ref() {
                Some(shortcuts) => Some(shortcuts.operation.lock().await),
                None => None,
            };
            let admission = admission.as_ref().unwrap();
            let previous_shortcuts = admission
                .with_runtime(|runtime| {
                    require_settings_account(runtime, expected_account.as_deref())?;
                    state
                        .get_for_owner(owner)
                        .map(|settings| settings.screenshot_shortcuts)
                })
                .await?;
            let next = match patch.as_ref() {
                Some(patch) => shared::patch(&state.get_for_owner(owner)?, patch)?,
                None => settings.clone(),
            };
            let next_shortcuts = normalize_settings(next)?.screenshot_shortcuts;
            let shortcut_changed = previous_shortcuts != next_shortcuts;
            if shortcut_changed && let Some(shortcuts) = shortcuts.as_ref() {
                shortcuts
                    .apply(&app, admission.lease(), &next_shortcuts)
                    .await?;
            }
            let saved = admission
                .with_runtime(|runtime| {
                    require_settings_account(runtime, expected_account.as_deref())?;
                    if state.snapshot(owner)?.0 != entry_revision.unwrap() {
                        return Err(CommandError::Authorization(
                            "settings superseded during verification".into(),
                        ));
                    }
                    let previous = state.get_for_owner(owner)?;
                    let settings = match patch.as_ref() {
                        Some(patch) => shared::patch(&previous, patch)?,
                        None => settings.clone(),
                    };
                    let settings = normalize_settings(settings)?;
                    let (mut settings, clear_user) =
                        preserve_login_bookkeeping(settings, &previous);
                    // Persist the old visibility boundary atomically with a longer window.
                    // Delayed cleanup or restart must never resurrect already hidden history.
                    settings.hidden_through_ms = previous.hidden_through_ms;
                    if settings.relaxes(&previous) {
                        settings.hidden_through_ms = previous.hidden_through_ms.max(
                            runtime
                                .handle()
                                .expiry_now()
                                .saturating_sub(previous.window_ms()),
                        );
                    }
                    let path = state.account_path(owner)?;
                    let account = config_store::prepare_account_write(
                        &path,
                        &AccountSettings::from(&settings),
                    )?;
                    let old_global = state.global_controls(&previous);
                    let global = state.global_controls(&settings);
                    let global_path = if global != old_global {
                        let path = state.global_path(&app)?;
                        config_store::write_account(&path, &global)?;
                        Some(path)
                    } else {
                        None
                    };
                    let saved = account.commit().and_then(|_| {
                        // Only edited portable keys acquire a new revision, after the
                        // local settings file accepts the edit.
                        for (key, value) in shared::changed(&previous, &settings) {
                            if let Err(error) = runtime.handle().set_account_preference(
                                mesh_talk_core::node::SyncCategory::Appearance,
                                key,
                                Some(value),
                            ) {
                                config_store::write_account(
                                    &path,
                                    &AccountSettings::from(&previous),
                                )?;
                                return Err(error.into());
                            }
                        }
                        Ok(())
                    });
                    if let Err(error) = saved {
                        if let Some(path) = global_path {
                            config_store::write_account(&path, &old_global)?;
                        }
                        return Err(error);
                    }
                    settings.install_local_policy(&runtime.handle());
                    state.update_for_owner(owner, settings)?;
                    Ok(clear_user)
                })
                .await;
            if saved.is_err()
                && shortcut_changed
                && let Some(shortcuts) = shortcuts.as_ref()
                && let Err(error) = shortcuts
                    .apply(&app, admission.lease(), &previous_shortcuts)
                    .await
            {
                log::error!(
                    "Could not restore screenshot shortcuts after failed settings save: {error}"
                );
            }
            if let Some(user) = saved? {
                credential_cleanup = Some(crate::commands::spawn_saved_credential_cleanup(
                    credential_auth
                        .take()
                        .expect("saved-login changes own auth ordering"),
                    user,
                ));
            }
        }
        None => {
            let clear_user = app_state
                .session()
                .without_session(entry_generation, || {
                    let previous = state.get();
                    let settings = match patch.as_ref() {
                        Some(patch) => shared::patch(&previous, patch)?,
                        None => settings,
                    };
                    let (settings, clear_user) =
                        preserve_login_bookkeeping(normalize_settings(settings)?, &previous);
                    let mut global = state.global_controls(&settings);
                    global.discovery_port = previous.discovery_port;
                    config_store::write_account(&state.global_path(&app)?, &global)?;
                    state.update_without_owner(settings)?;
                    Ok::<_, CommandError>(clear_user)
                })
                .map_err(CommandError::Authorization)??;
            if let Some(user) = clear_user {
                credential_cleanup = Some(crate::commands::spawn_saved_credential_cleanup(
                    credential_auth
                        .take()
                        .expect("saved-login changes own auth ordering"),
                    user,
                ));
            }
        }
    }

    drop(_save);
    drop(credential_auth);
    // Apply the durable account preference to its running node, if still current.
    // Its owned task starts before awaiting native credential cleanup: a blocked
    // Keychain cannot postpone a committed network privacy or retention policy.
    let application = if let (Some(owner), Some(admission)) = (owner, admission) {
        let (revision, settings) = state.snapshot(&owner)?;
        // Persistence succeeds even when a concurrent save or logout supersedes live application.
        let state = state.inner().clone();
        Some(tokio::spawn(async move {
            apply_running_settings(admission, state, owner, revision, settings).await
        }))
    } else {
        None
    };
    if let Some(application) = application {
        let _ = application.await;
    }
    if let Some(cleanup) = credential_cleanup {
        cleanup
            .await
            .map_err(|_| CommandError::Service("Saved-login cleanup worker stopped".into()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unreadable_account_settings_retire_login_and_preserve_recoverable_file() {
        let root = tempfile::tempdir().unwrap();
        let auth = crate::state::AppState::new(crate::services::auth_service::AuthService::new(
            Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().into()),
            )),
        ));
        let user = crate::services::user::User {
            user_id: "alice".into(),
            name: "Alice".into(),
            account_login_name: None,
            display_name: "Alice".into(),
            address: String::new(),
            created_at: 0,
            last_seen: 0,
            is_online: true,
        };
        let state = SettingsState::isolated(root.path().join(SETTINGS_FILE));
        let path = state.account_path("alice").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lease = auth
            .session()
            .publish("old".into(), user.clone(), "pw".into());
        state.activate_session(&auth, &lease).await.unwrap();
        std::fs::write(&path, b"{").unwrap();
        let lease = auth
            .session()
            .publish("corrupt".into(), user.clone(), "pw".into());
        assert!(matches!(
            state.activate_session(&auth, &lease).await,
            Err(CommandError::Io(_))
        ));
        assert!(auth.session().capture().is_err());
        assert!(state.get_for_owner("alice").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
        std::fs::write(&path, b"[]").unwrap();
        assert!(state.activate("alice").is_err());
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(state.activate("alice").is_err());
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, br#"{"download_dir":"my-files"}"#).unwrap();
        let lease = auth.session().publish("repaired".into(), user, "pw".into());
        state.activate_session(&auth, &lease).await.unwrap();
        assert_eq!(
            state.get_for_owner("alice").unwrap().download_dir,
            "my-files"
        );
    }

    #[test]
    fn installation_update_mode_survives_channel_and_account_changes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(SETTINGS_FILE);
        let state = SettingsState::isolated(path.clone());
        assert_eq!(
            state.mode_preference(&path, None).unwrap(),
            UpdateMode::Download
        );
        assert!(!path.exists());
        state
            .mode_preference(&path, Some(UpdateMode::Manual))
            .unwrap();
        state
            .channel_preference(&path, Some(crate::updates::UpdateChannel::Nightly), None)
            .unwrap();
        state.set(AppSettings::default());
        assert_eq!(
            state.global_controls(&AppSettings::default()).update_mode,
            UpdateMode::Manual
        );
        let reopened = SettingsState::isolated(path.clone());
        let app = tauri::test::mock_app();
        load_into_state(app.handle(), &reopened).unwrap();
        assert!(
            reopened
                .mode_preference(root.path(), Some(UpdateMode::Check))
                .is_err()
        );
        assert_eq!(
            reopened.mode_preference(&path, None).unwrap(),
            UpdateMode::Manual
        );
    }

    #[test]
    fn installation_channel_recovers_after_reload_and_import_cannot_replace_explicit_choice() {
        use crate::updates::UpdateChannel::{Nightly, Stable};
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(SETTINGS_FILE);
        let state = SettingsState::isolated(path.clone());
        let app = tauri::test::mock_app();
        load_into_state(app.handle(), &state).unwrap();
        assert!(!path.exists());
        assert_eq!(
            state
                .channel_preference(&path, None, Some(Nightly))
                .unwrap(),
            Nightly
        );
        assert_eq!(
            state.channel_preference(&path, Some(Stable), None).unwrap(),
            Stable
        );
        let reopened = SettingsState::isolated(path.clone());
        load_into_state(app.handle(), &reopened).unwrap();
        assert_eq!(
            reopened
                .channel_preference(&path, None, Some(Nightly))
                .unwrap(),
            Stable
        );
        let invalid = root.path().join("directory");
        std::fs::create_dir(&invalid).unwrap();
        assert!(
            reopened
                .channel_preference(&invalid, Some(Nightly), None)
                .is_err()
        );
        assert_eq!(
            reopened.channel_preference(&path, None, None).unwrap(),
            Stable
        );
        assert_eq!(
            config_store::read_account::<GlobalSettings>(&path)
                .unwrap()
                .update_channel,
            Some(Stable)
        );
        std::fs::write(&path, b"{").unwrap();
        assert!(load_into_state(app.handle(), &reopened).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
    }

    #[test]
    fn chat_reading_preferences_restore_per_local_account() {
        let root = tempfile::tempdir().unwrap();
        let global_path = root.path().join(SETTINGS_FILE);
        let state = SettingsState::isolated(global_path.clone());
        let alice = state.account_path("alice").unwrap();
        config_store::write_account(&alice, &serde_json::json!({"notifications": false})).unwrap();
        state.activate("alice").unwrap();
        let legacy = state.get_for_owner("alice").unwrap();
        assert!(!legacy.notifications);
        let defaults = serde_json::json!({
            "chat_message_side": "right",
            "chat_message_spacing": "comfortable",
            "chat_text_size": "standard",
            "personal_chat_collapsed": false,
            "workspace_navigation": "auto",
            "compact_split_navigation": true,
            "conversation_list_collapsed": false,
            "workspace_order": ["forum","moments","drive","favorites"],
        });
        let edits = serde_json::json!({
            "chat_message_side": "left",
            "chat_message_spacing": "compact",
            "chat_text_size": "larger",
            "personal_chat_collapsed": true,
            "workspace_navigation": "hidden",
            "compact_split_navigation": false,
            "conversation_list_collapsed": true,
            "workspace_order": ["drive","forum"],
        });
        let assert_preferences = |settings: &AppSettings, expected: &serde_json::Value| {
            let settings = serde_json::to_value(settings).unwrap();
            for (key, value) in expected.as_object().unwrap() {
                assert_eq!(&settings[key], value, "{key}");
            }
        };
        assert_preferences(&legacy, &defaults);
        for invalid in [
            serde_json::json!(["drive", "drive"]),
            serde_json::json!(["other"]),
        ] {
            assert!(
                shared::patch(&legacy, &serde_json::json!({"workspace_order":invalid})).is_err()
            );
        }
        assert!(shared::chat_reading_patch(&edits));
        let changed = shared::patch(&legacy, &edits).unwrap();
        assert!(!shared::installation_patch(&edits));
        assert!(shared::changed(&legacy, &changed).is_empty());
        for key in edits.as_object().unwrap().keys() {
            assert!(!shared::values(&changed).contains_key(&format!("settings.{key}")));
            assert!(shared::patch(&legacy, &serde_json::json!({(key): "invalid"})).is_err());
        }
        config_store::write_account(&alice, &AccountSettings::from(&changed)).unwrap();
        let reopened = SettingsState::isolated(global_path);
        reopened.activate("bob").unwrap();
        assert!(reopened.get_for_owner("alice").is_err());
        assert_preferences(&reopened.get_for_owner("bob").unwrap(), &defaults);
        reopened.activate("alice").unwrap();
        let restored = reopened.get_for_owner("alice").unwrap();
        assert_preferences(&restored, &edits);
        assert!(!restored.notifications);
        let resized =
            shared::patch(&restored, &serde_json::json!({"chat_text_size": "large"})).unwrap();
        assert_eq!(
            serde_json::to_value(resized).unwrap()["chat_text_size"],
            "large"
        );
    }

    #[test]
    fn speech_defaults_migrate_without_syncing_or_losing_the_language() {
        for (language, expected) in [
            (None, false),
            (Some(""), false),
            (Some("zh-CN"), true),
            (Some("system"), true),
        ] {
            let old: AccountSettings =
                serde_json::from_value(serde_json::json!({"speech_language":language})).unwrap();
            let mut app = old.with_global(&GlobalSettings::default());
            assert_eq!(app.speech_auto_transcribe, expected);
            app.speech_auto_transcribe = !expected;
            assert!(!shared::values(&app).contains_key("settings.speech_auto_transcribe"));
            let restored = AccountSettings::from(&app).with_global(&GlobalSettings::default());
            assert_eq!(restored.speech_auto_transcribe, !expected);
            assert_eq!(restored.speech_language, app.speech_language);
        }
    }

    #[test]
    fn draft_shortcut_is_local_and_cannot_override_capture_or_undo() {
        let mut value = AppSettings::default();
        for key in [
            "CommandOrControl+KeyZ",
            "CommandOrControl+KeyY",
            "Control+KeyY",
            "CommandOrControl+Shift+KeyX",
            "Tab",
        ] {
            value.draft_translation_shortcut = Some(key.into());
            assert!(normalize_settings(value.clone()).is_err());
        }
        value.draft_translation_shortcut = Some("Control+KeyY".into());
        let upgraded = AccountSettings::from(&value).with_global(&GlobalSettings::default());
        assert_eq!(upgraded.draft_translation_shortcut.as_deref(), Some(""));
        assert!(upgraded.validate_local().is_ok());
        value.draft_translation_shortcut = Some("CommandOrControl+Shift+KeyL".into());
        assert!(normalize_settings(value.clone()).is_ok());
        assert!(!shared::values(&value).contains_key("settings.draft_translation_shortcut"));
        value.speech_language = Some("zh-CN".into());
        value.speech_shortcut = value.draft_translation_shortcut.clone();
        assert!(value.validate_local().is_err());
        value.speech_shortcut = Some("CommandOrControl+Shift+KeyM".into());
        assert!(value.validate_local().is_ok());
        assert!(!shared::values(&value).contains_key("settings.speech_language"));
        let local = AccountSettings::from(&value);
        let restored: AccountSettings =
            serde_json::from_slice(&serde_json::to_vec(&local).unwrap()).unwrap();
        assert_eq!(restored.speech_language, value.speech_language);
        assert_eq!(restored.speech_shortcut, value.speech_shortcut);
        assert_eq!(
            restored.draft_translation_shortcut,
            value.draft_translation_shortcut
        );
    }

    #[test]
    fn screenshot_shortcuts_persist_per_device_without_portable_export() {
        let initial = AppSettings::default();
        let mut changed = initial.clone();
        changed.screenshot_shortcuts.global = true;
        changed.screenshot_shortcuts.capture = Some("Alt+Shift+KeyS".into());
        assert!(shared::changed(&initial, &changed).is_empty());
        assert!(!shared::values(&changed).contains_key("settings.screenshot_shortcuts"));
        let account: AccountSettings =
            serde_json::from_str(&serde_json::to_string(&AccountSettings::from(&changed)).unwrap())
                .unwrap();
        assert_eq!(
            account
                .with_global(&GlobalSettings::default())
                .screenshot_shortcuts,
            changed.screenshot_shortcuts
        );
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first.json");
        let second = root.path().join("second.json");
        config_store::write_account(&first, &account).unwrap();
        let state = SettingsState::default();
        state.activate_at("first", &first).unwrap();
        assert_eq!(
            state.get().screenshot_shortcuts,
            changed.screenshot_shortcuts
        );
        state.activate_at("second", &second).unwrap();
        assert_eq!(
            state.get().screenshot_shortcuts,
            initial.screenshot_shortcuts
        );
        state.activate_at("first", &first).unwrap();
        assert_eq!(
            state.get().screenshot_shortcuts,
            changed.screenshot_shortcuts
        );
    }

    #[test]
    fn startup_verification_defaults_protected_and_stays_installation_local() {
        let old: GlobalSettings = serde_json::from_str("{}").unwrap();
        let value = serde_json::to_value(old).unwrap();
        assert_eq!(value["startup_verification"], true);
        let mut settings = serde_json::to_value(AppSettings::default()).unwrap();
        settings["startup_verification"] = serde_json::json!(false);
        let settings: AppSettings = serde_json::from_value(settings).unwrap();
        let global = GlobalSettings::from(&settings);
        assert_eq!(
            serde_json::to_value(&global).unwrap()["startup_verification"],
            false
        );
        assert_eq!(
            serde_json::to_value(AccountSettings::default().with_global(&global)).unwrap()["startup_verification"],
            false
        );
        assert!(!shared::values(&settings).contains_key("settings.startup_verification"));
    }

    #[tokio::test]
    async fn denied_saved_login_change_leaves_acknowledged_settings_untouched() {
        assert_denied_settings_change(serde_json::json!({"stay_signed_in": true})).await;
    }

    #[tokio::test]
    async fn denied_discovery_port_change_leaves_installation_untouched() {
        assert_denied_settings_change(serde_json::json!({"discovery_port": 51000})).await;
    }

    async fn assert_denied_settings_change(patch: serde_json::Value) {
        use tauri::Manager;
        let root = tempfile::tempdir().unwrap();
        let auth = crate::state::AppState::new(crate::services::auth_service::AuthService::new(
            Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().into()),
            )),
        ));
        let user = crate::services::user::User {
            user_id: "settings-owner".into(),
            name: "Owner".into(),
            account_login_name: None,
            display_name: "Owner".into(),
            address: "fixture".into(),
            created_at: 0,
            last_seen: 0,
            is_online: true,
        };
        auth.session().publish("session".into(), user, "pw".into());
        let state = SettingsState::isolated(root.path().join("settings.json"));
        state.set(AppSettings {
            stay_signed_in: false,
            ..AppSettings::default()
        });
        state
            .activate_at("settings-owner", &root.path().join("account.json"))
            .unwrap();
        auth.app_lock()
            .set_identity_verifier(|| Err(CommandError::Authentication("Invalid password".into())));
        let app = tauri::test::mock_builder()
            .manage(auth)
            .manage(state.clone())
            .manage(crate::chat_commands::NodeState::empty())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let result = set_app_settings(
            app.handle().clone(),
            app.state(),
            app.state(),
            app.state(),
            Some("settings-owner".into()),
            state.get(),
            Some(patch),
            None,
            None,
        )
        .await;
        assert!(matches!(result, Err(CommandError::Auth(_))));
        assert!(!state.get().stay_signed_in);
        assert_eq!(state.get().discovery_port, None);
        assert!(!root.path().join("settings.json").exists());
        assert!(!root.path().join("account.json").exists());
    }

    #[tokio::test]
    async fn successful_settings_save_releases_serialization_before_live_application() {
        use tauri::Manager;
        let root = tempfile::tempdir().unwrap();
        let auth = crate::state::AppState::new(crate::services::auth_service::AuthService::new(
            Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().into()),
            )),
        ));
        let user = crate::services::user::User {
            user_id: "settings-success-owner".into(),
            name: "Owner".into(),
            account_login_name: None,
            display_name: "Owner".into(),
            address: "fixture".into(),
            created_at: 0,
            last_seen: 0,
            is_online: true,
        };
        let lease = auth.session().publish("session".into(), user, "pw".into());
        let state = SettingsState::isolated(root.path().join("settings.json"));
        state
            .activate_at(lease.owner(), &root.path().join("missing.json"))
            .unwrap();
        let node = crate::chat_commands::NodeState::empty();
        let runtime = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            lease.owner(),
            "Owner",
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        let account = runtime.account_id().to_owned();
        *node.0.write().await = Some(runtime);
        let app = tauri::test::mock_builder()
            .manage(auth.clone())
            .manage(state.clone())
            .manage(node.clone())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            set_app_settings(
                app.handle().clone(),
                app.state(),
                app.state(),
                app.state(),
                Some(lease.owner().into()),
                state.get(),
                Some(serde_json::json!({"ringtone": "digital"})),
                Some(account.clone()),
                None,
            ),
        )
        .await
        .expect("save must release serialization before applying")
        .unwrap();
        assert_eq!(state.get().ringtone, "digital");
        let local_patch = |expected_account, patch| {
            set_app_settings(
                app.handle().clone(),
                app.state(),
                app.state(),
                app.state(),
                Some(lease.owner().into()),
                state.get(),
                Some(patch),
                expected_account,
                None,
            )
        };
        let left = || serde_json::json!({"chat_message_side": "left"});
        let opus = |enabled: bool| serde_json::json!({"group_voice_opus": enabled});
        assert!(matches!(
            local_patch(Some("stale".into()), left()).await,
            Err(CommandError::Authorization(_))
        ));
        assert_eq!(state.get().chat_message_side, ChatMessageSide::Right);
        assert!(matches!(
            local_patch(Some("stale".into()), opus(false)).await,
            Err(CommandError::Authorization(_))
        ));
        assert!(state.get().group_voice_opus);
        // Renderer-only changes leave in-flight node policy and retention work valid.
        let policy_revision = state.snapshot(lease.owner()).unwrap().0;
        local_patch(Some(account.clone()), left()).await.unwrap();
        assert_eq!(state.snapshot(lease.owner()).unwrap().0, policy_revision);
        assert_eq!(state.get().chat_message_side, ChatMessageSide::Left);
        local_patch(Some(account.clone()), opus(false))
            .await
            .unwrap();
        assert!(!state.get().group_voice_opus);
        assert_eq!(state.snapshot(lease.owner()).unwrap().0, policy_revision);
        let chat_file = state.account_path(lease.owner()).unwrap();
        let stored: AccountSettings = config_store::read_account(&chat_file).unwrap();
        assert!(!stored.group_voice_opus);
        let saved_chat_file = root.path().join("saved-account.json");
        std::fs::rename(&chat_file, &saved_chat_file).unwrap();
        std::fs::create_dir(&chat_file).unwrap();
        // Replaying the same edit needs no write; a failed replacement keeps the accepted value.
        local_patch(Some(account.clone()), left()).await.unwrap();
        assert!(matches!(
            local_patch(
                Some(account.clone()),
                serde_json::json!({"chat_message_side": "right"})
            )
            .await,
            Err(CommandError::Io(_))
        ));
        assert_eq!(state.get().chat_message_side, ChatMessageSide::Left);
        local_patch(Some(account.clone()), opus(false))
            .await
            .unwrap();
        assert!(matches!(
            local_patch(Some(account.clone()), opus(true)).await,
            Err(CommandError::Io(_))
        ));
        assert!(!state.get().group_voice_opus);
        std::fs::remove_dir(&chat_file).unwrap();
        std::fs::rename(saved_chat_file, &chat_file).unwrap();

        assert!(state.account_path(lease.owner()).unwrap().exists());
        assert!(state.1.try_lock().is_ok());
        let global_path = root.path().join("settings.json");
        let set_port = || {
            set_app_settings(
                app.handle().clone(),
                app.state(),
                app.state(),
                app.state(),
                Some(lease.owner().into()),
                state.get(),
                Some(serde_json::json!({"discovery_port": 51000})),
                Some(account.clone()),
                None,
            )
        };
        std::fs::create_dir(&global_path).unwrap();
        auth.app_lock().set_identity_verifier(|| Ok(()));
        assert!(matches!(set_port().await, Err(CommandError::Io(_))));
        assert_eq!(state.get().discovery_port, None);
        let account_path = state.account_path(lease.owner()).unwrap();
        let before = std::fs::read(&account_path).unwrap();
        let previous = state.get();
        let failed = set_app_settings(
            app.handle().clone(), app.state(), app.state(), app.state(),
            Some(lease.owner().into()), previous.clone(),
            Some(serde_json::json!({"minimize_to_tray": !previous.minimize_to_tray, "ringtone": "classic"})),
            Some(account.clone()), None,
        ).await;
        assert!(matches!(failed, Err(CommandError::Io(_))));
        assert_eq!(std::fs::read(&account_path).unwrap(), before);
        assert_eq!(state.get().minimize_to_tray, previous.minimize_to_tray);
        assert_eq!(state.get().ringtone, previous.ringtone);
        std::fs::remove_dir(&global_path).unwrap();
        let account_path = state.account_path(lease.owner()).unwrap();
        let account_before = std::fs::read(&account_path).unwrap();
        auth.app_lock().set_identity_verifier(|| Ok(()));
        set_port().await.unwrap();
        let global = config_store::read_account::<GlobalSettings>(&global_path).unwrap();
        assert_eq!(global.discovery_port.unwrap().get(), 51000);
        assert_eq!(state.get().discovery_port, global.discovery_port);
        assert_eq!(std::fs::read(&account_path).unwrap(), account_before);
        auth.app_lock()
            .set_identity_verifier(|| panic!("unchanged port must not prompt"));
        set_port().await.unwrap();
        node.0.write().await.take().unwrap().stop().await;
    }

    #[test]
    fn imported_settings_keep_local_protections_and_accept_stronger_preferences() {
        let previous = AppSettings::default().with_privacy_level(PrivacyLevel::Strict);
        let mut imported = AppSettings::default().with_privacy_level(PrivacyLevel::Custom);
        imported.auto_lock_seconds = 30;
        imported.ringtone = "digital".into();
        let next = protect_imported_settings(&previous, imported);
        assert_eq!(next.auto_lock_seconds, 30);
        assert!(next.lock_when_hidden);
        assert!(next.confirm_sensitive_copy);
        assert!(!next.notification_preview);
        assert_eq!(next.clipboard_clear_seconds, 30);
        assert_eq!(next.ringtone, "digital");
        assert_eq!(next.privacy_level, PrivacyLevel::Custom);
        assert!(!requires_identity_verification(&previous, &next));
        assert_eq!(normalize_settings(next).unwrap().auto_lock_seconds, 30);
    }

    #[test]
    fn sensitive_settings_compare_effective_protections() {
        let strict = AppSettings::default().with_privacy_level(PrivacyLevel::Strict);
        let mut cosmetic = strict.clone();
        cosmetic.ringtone = "other".into();
        assert!(!requires_identity_verification(&strict, &cosmetic));
        assert!(requires_identity_verification(
            &strict,
            &AppSettings::default()
        ));
        assert!(!requires_identity_verification(
            &AppSettings::default(),
            &strict
        ));
        let mut custom = strict.clone();
        custom.privacy_level = PrivacyLevel::Custom;
        custom.auto_lock_seconds = 120;
        assert!(requires_identity_verification(&strict, &custom));
        custom = strict.clone();
        custom.notification_preview = true;
        assert!(requires_identity_verification(&strict, &custom));
        let mut signed_out = strict.clone();
        signed_out.stay_signed_in = false;
        assert!(requires_identity_verification(&signed_out, &strict));
    }

    #[tokio::test]
    async fn startup_reads_local_settings_before_the_cryptographic_runtime_is_ready() {
        use tauri::Manager;
        let root = tempfile::tempdir().unwrap();
        let app = crate::state::AppState::new(crate::services::auth_service::AuthService::new(
            Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
            )),
        ));
        let user = crate::services::user::User {
            user_id: "startup-settings-owner".into(),
            account_login_name: None,
            name: "settings".into(),
            display_name: "Settings".into(),
            address: "local".into(),
            created_at: 0,
            last_seen: 0,
            is_online: true,
        };
        app.session().publish("first".into(), user, "pw".into());
        let settings = SettingsState::default();
        settings.0.lock().unwrap().owner = Some("startup-settings-owner".into());
        settings
            .update_for_owner(
                "startup-settings-owner",
                AppSettings {
                    notifications: false,
                    ..AppSettings::default()
                },
            )
            .unwrap();
        let host = tauri::test::mock_builder()
            .manage(app)
            .manage(settings)
            .manage(crate::chat_commands::NodeState::empty())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let values = get_app_settings(
            host.state(),
            host.state(),
            host.state(),
            Some("startup-settings-owner".into()),
            None,
        )
        .await
        .unwrap();
        assert!(!values.notifications);
        assert!(
            get_app_settings(
                host.state(),
                host.state(),
                host.state(),
                Some("wrong-owner".into()),
                None
            )
            .await
            .is_err()
        );
        assert!(
            get_app_settings(
                host.state(),
                host.state(),
                host.state(),
                Some("startup-settings-owner".into()),
                Some("not-started-account".into())
            )
            .await
            .is_err()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shared_settings_seed_project_without_echo_and_survive_restart_with_local_paths() {
        use mesh_talk_core::node::{NodeRuntime, SyncCategory};
        let root = tempfile::tempdir().unwrap();
        let app = crate::state::AppState::new(crate::services::auth_service::AuthService::new(
            Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
            )),
        ));
        let user = crate::services::user::User {
            user_id: "shared-settings-owner".into(),
            account_login_name: None,
            name: "settings".into(),
            display_name: "Settings".into(),
            address: "local".into(),
            created_at: 0,
            last_seen: 0,
            is_online: true,
        };
        app.session()
            .publish("first".into(), user.clone(), "pw".into());
        let nodes = crate::chat_commands::NodeState::empty();
        let runtime = NodeRuntime::start(
            root.path(),
            "shared-settings-owner",
            "Settings",
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        let account = runtime.account_id().to_owned();
        assert!(require_settings_account(&runtime, None).is_err());
        assert!(require_settings_account(&runtime, Some("wrong-account")).is_err());
        assert!(require_settings_account(&runtime, Some(&account)).is_ok());
        let handle = runtime.handle();
        *nodes.0.write().await = Some(runtime);
        let state = SettingsState::default();
        let path = config_store::account_path(root.path(), "shared-settings-owner", SETTINGS_FILE)
            .unwrap();
        state.activate_at("shared-settings-owner", &path).unwrap();
        state
            .update_for_owner(
                "shared-settings-owner",
                AppSettings {
                    ringtone: "marimba".into(),
                    download_dir: "/this-device".into(),
                    ..AppSettings::default()
                },
            )
            .unwrap();
        handle
            .set_device_sync_category(SyncCategory::Appearance, true)
            .unwrap();
        let admission = RuntimeAdmission::capture_current(&app, &nodes).unwrap();
        assert!(
            reconcile_shared_settings(
                &admission,
                &state,
                "shared-settings-owner",
                "wrong-account",
                true,
                root.path()
            )
            .await
            .is_err()
        );
        assert!(
            handle
                .account_preferences(SyncCategory::Appearance)
                .is_empty()
        );
        reconcile_shared_settings(
            &admission,
            &state,
            "shared-settings-owner",
            &account,
            false,
            root.path(),
        )
        .await
        .unwrap();
        assert!(
            handle
                .account_preferences(SyncCategory::Appearance)
                .is_empty(),
            "a new target never exports defaults"
        );
        handle
            .set_account_preference(
                SyncCategory::Appearance,
                "settings.notifications".into(),
                None,
            )
            .unwrap();
        reconcile_shared_settings(
            &admission,
            &state,
            "shared-settings-owner",
            &account,
            true,
            root.path(),
        )
        .await
        .unwrap();
        assert_eq!(
            handle.account_preferences(SyncCategory::Appearance).len(),
            15,
            "the existing notifications tombstone is one of the 15 portable fields"
        );
        assert!(
            handle
                .account_preferences(SyncCategory::Appearance)
                .iter()
                .find(|row| row.key == "settings.notifications")
                .unwrap()
                .value
                .is_none(),
            "source seeding preserves tombstones"
        );
        for (key, value) in [
            ("ringtone", "\"digital\""),
            ("notifications", "false"),
            ("physical_lan_only", "true"),
        ] {
            handle
                .set_account_preference(
                    SyncCategory::Appearance,
                    format!("settings.{key}"),
                    Some(value.into()),
                )
                .unwrap();
        }
        handle
            .set_device_sync_category(SyncCategory::Appearance, false)
            .unwrap();
        let paused = reconcile_shared_settings(
            &admission,
            &state,
            "shared-settings-owner",
            &account,
            false,
            root.path(),
        )
        .await
        .unwrap();
        assert_eq!(paused.ringtone, "marimba");
        assert!(!handle.physical_lan_only());
        handle
            .set_device_sync_category(SyncCategory::Appearance, true)
            .unwrap();
        let before: std::collections::BTreeMap<_, _> = handle
            .account_preferences(SyncCategory::Appearance)
            .into_iter()
            .map(|row| (row.key.clone(), row))
            .collect();
        let applied = reconcile_shared_settings(
            &admission,
            &state,
            "shared-settings-owner",
            &account,
            false,
            root.path(),
        )
        .await
        .unwrap();
        assert_eq!(applied.ringtone, "digital");
        assert!(!applied.notifications);
        assert!(
            handle.physical_lan_only(),
            "import applies existing native runtime policy"
        );
        assert_eq!(applied.download_dir, "/this-device");
        let after: std::collections::BTreeMap<_, _> = handle
            .account_preferences(SyncCategory::Appearance)
            .into_iter()
            .map(|row| (row.key.clone(), row))
            .collect();
        assert_eq!(before, after, "remote application creates no new revisions");
        assert!(!state.needs_application(nodes.0.read().await.as_ref().unwrap(), &admission));
        // Model a durable projection whose live application was interrupted by
        // locking: the next unchanged snapshot must retry, without re-export.
        state.0.lock().unwrap().applied = None;
        handle
            .set_physical_lan_only_if(false, |commit| commit())
            .await
            .unwrap();
        reconcile_shared_settings(
            &admission,
            &state,
            "shared-settings-owner",
            &account,
            false,
            root.path(),
        )
        .await
        .unwrap();
        assert!(handle.physical_lan_only());
        assert!(!state.needs_application(nodes.0.read().await.as_ref().unwrap(), &admission));
        app.session()
            .publish("replacement".into(), user, "pw".into());
        assert!(
            reconcile_shared_settings(
                &admission,
                &state,
                "shared-settings-owner",
                &account,
                true,
                root.path()
            )
            .await
            .is_err()
        );
        drop(handle);
        let retired = nodes
            .0
            .write()
            .await
            .take()
            .unwrap()
            .stop_for_storage()
            .await;
        retired
            .close()
            .expect("the previous settings runtime must close its profile before reopen");
        let restarted = NodeRuntime::start(
            root.path(),
            "shared-settings-owner",
            "Settings",
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        let reopened: std::collections::BTreeMap<_, _> = restarted
            .handle()
            .account_preferences(SyncCategory::Appearance)
            .into_iter()
            .map(|row| (row.key.clone(), row))
            .collect();
        assert_eq!(after, reopened);
        let replacement_admission = RuntimeAdmission::capture_current(&app, &nodes).unwrap();
        assert!(
            state.needs_application(&restarted, &replacement_admission),
            "a new runtime never inherits an old applied token"
        );
        state.activate_at("shared-settings-owner", &path).unwrap();
        assert_eq!(state.get().ringtone, "digital");
        assert_eq!(state.get().download_dir, "/this-device");
        restarted
            .stop_for_storage()
            .await
            .close()
            .expect("the restarted settings runtime must release its profile");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn delayed_settings_application_rejects_newer_disabled_save_and_same_owner_relogin() {
        for replace_session in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let app = crate::state::AppState::new(crate::services::auth_service::AuthService::new(
                Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                    mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
                )),
            ));
            let user = crate::services::user::User {
                user_id: "settings-owner".into(),
                account_login_name: None,
                name: "settings".into(),
                display_name: "Settings".into(),
                address: "local".into(),
                created_at: 0,
                last_seen: 0,
                is_online: true,
            };
            app.session()
                .publish("original".into(), user.clone(), "pw".into());
            let node = crate::chat_commands::NodeState::empty();
            let runtime = mesh_talk_core::node::NodeRuntime::start(
                root.path(),
                "settings-owner",
                "Settings",
                "pw",
                0,
                |_| {},
                |_| {},
                |_| {},
                |_| {},
                |_| {},
            )
            .await
            .unwrap();
            let handle = runtime.handle();
            *node.0.write().await = Some(runtime);
            let state = SettingsState::default();
            state.0.lock().unwrap().owner = Some("settings-owner".into());
            state
                .update_for_owner(
                    "settings-owner",
                    AppSettings {
                        retention_days: 1,
                        physical_lan_only: true,
                        origin_sharing_enabled: true,
                        ..AppSettings::default()
                    },
                )
                .unwrap();
            let (revision, settings) = state.snapshot("settings-owner").unwrap();
            let admission = RuntimeAdmission::capture_current(&app, &node).unwrap();
            let serialization = state.1.clone().lock_owned().await;
            let pending_state = state.clone();
            let pending = tokio::spawn(async move {
                apply_running_settings(
                    admission,
                    pending_state,
                    "settings-owner".into(),
                    revision,
                    settings,
                )
                .await
            });
            if replace_session {
                app.session()
                    .publish("replacement".into(), user, "pw".into());
            } else {
                state
                    .update_for_owner("settings-owner", AppSettings::default())
                    .unwrap();
            }
            drop(serialization);
            assert!(pending.await.unwrap().is_err());
            assert!(
                !handle.physical_lan_only(),
                "obsolete settings cannot commit runtime policy or reach retention pruning"
            );
            assert!(
                !handle.origin_sharing_enabled(),
                "obsolete settings cannot enable origin disclosure"
            );
            node.0.write().await.take().unwrap().stop().await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn startup_relay_policy_rejects_authority_or_revision_change_during_policy_wait() {
        for change in ["settings", "relogin", "logout", "lock", "current"] {
            let root = tempfile::tempdir().unwrap();
            let app = crate::state::AppState::new(crate::services::auth_service::AuthService::new(
                Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                    mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
                )),
            ));
            let user = crate::services::user::User {
                user_id: "settings-owner".into(),
                account_login_name: None,
                name: "settings".into(),
                display_name: "Settings".into(),
                address: "local".into(),
                created_at: 0,
                last_seen: 0,
                is_online: true,
            };
            app.session()
                .publish("original".into(), user.clone(), "pw".into());
            let node = crate::chat_commands::NodeState::empty();
            let runtime = mesh_talk_core::node::NodeRuntime::start(
                root.path(),
                "settings-owner",
                "Settings",
                "pw",
                0,
                |_| {},
                |_| {},
                |_| {},
                |_| {},
                |_| {},
            )
            .await
            .unwrap();
            let handle = runtime.handle();
            *node.0.write().await = Some(runtime);
            let state = SettingsState::default();
            state.0.lock().unwrap().owner = Some("settings-owner".into());
            state
                .update_for_owner(
                    "settings-owner",
                    AppSettings {
                        physical_lan_only: true,
                        origin_sharing_enabled: true,
                        ..AppSettings::default()
                    },
                )
                .unwrap();
            let (revision, settings) = state.snapshot("settings-owner").unwrap();
            let admission = RuntimeAdmission::capture_current(&app, &node).unwrap();
            let (entered, held) = std::sync::mpsc::channel();
            let (release, resumed) = std::sync::mpsc::channel();
            let holder_node = handle.clone();
            let holder = std::thread::spawn(move || {
                tauri::async_runtime::block_on(holder_node.set_invisible_if(false, move || {
                    entered.send(()).unwrap();
                    resumed.recv().unwrap();
                    Err(std::io::Error::other("test holder makes no mutation"))
                }))
            });
            held.recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let runtime_guard = node.0.write().await;
            let runtime = runtime_guard.as_ref().unwrap();
            let result = {
                let pending = apply_relay_settings(
                    runtime,
                    &admission,
                    &state,
                    "settings-owner",
                    revision,
                    &settings,
                );
                tokio::pin!(pending);
                tokio::select! {
                    biased;
                    result = &mut pending => panic!("policy gate was not held: {result:?}"),
                    _ = tokio::task::yield_now() => {}
                }
                match change {
                    "settings" => {
                        state
                            .update_for_owner("settings-owner", AppSettings::default())
                            .unwrap();
                    }
                    "relogin" => {
                        app.session()
                            .publish("replacement".into(), user, "pw".into());
                    }
                    "logout" => app.session().clear(),
                    "lock" => {
                        use tauri::Manager;
                        let host = tauri::test::mock_builder()
                            .manage(app.clone())
                            .manage(app.app_lock().clone())
                            .build(tauri::test::mock_context(tauri::test::noop_assets()))
                            .unwrap();
                        crate::app_lock::lock_app(host.state(), host.state()).unwrap();
                    }
                    _ => {}
                }
                release.send(()).unwrap();
                pending.await
            };
            drop(runtime_guard);
            assert!(holder.join().unwrap().is_err());
            assert_eq!(
                result.is_ok(),
                change == "current",
                "startup result for {change}"
            );
            assert_eq!(
                handle.physical_lan_only(),
                change == "current",
                "startup policy for {change}"
            );
            assert_eq!(
                handle.origin_sharing_enabled(),
                change == "current",
                "origin disclosure policy for {change}"
            );
            if change == "current" || change == "lock" {
                let authority = crate::chat_commands::RuntimeAuthority::request(
                    app.session().clone(),
                    admission.lease().clone(),
                    node.clone(),
                )
                .unwrap();
                handle.set_origin_sharing_enabled(false).await;
                let prepared =
                    prepare_origin_for_publication(&handle, &authority, &app, &state).await;
                assert_eq!(prepared.is_ok(), change == "current");
                assert_eq!(handle.origin_sharing_enabled(), change == "current");
            }
            node.0.write().await.take().unwrap().stop().await;
        }
    }

    #[test]
    fn stale_retention_commit_cannot_run_after_newer_save_disables_retention() {
        let state = SettingsState::default();
        state.0.lock().unwrap().owner = Some("alice".into());
        state
            .update_for_owner(
                "alice",
                AppSettings {
                    retention_days: 1,
                    ..AppSettings::default()
                },
            )
            .unwrap();
        let (revision, _) = state.snapshot("alice").unwrap();
        let (release, waiting) = std::sync::mpsc::channel();
        let queued_state = state.clone();
        let pending = std::thread::spawn(move || {
            waiting.recv().unwrap();
            let mut pruned = false;
            let result = queued_state.commit_current("alice", revision, || {
                pruned = true;
                Ok(())
            });
            assert!(result.is_err());
            assert!(!pruned);
        });
        state
            .update_for_owner("alice", AppSettings::default())
            .unwrap();
        release.send(()).unwrap();
        pending.join().unwrap();
    }

    #[test]
    fn optional_features_are_local_and_drive_sharing_stays_paused() {
        let legacy: AccountSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.optional_features, OptionalFeatures::default());
        let change = |current: &AppSettings, switches: serde_json::Value| {
            normalize_settings(
                shared::patch(current, &serde_json::json!({"optional_features":switches})).unwrap(),
            )
            .unwrap()
        };
        let app = change(
            &AppSettings::default(),
            serde_json::json!({"drive":false,"forum":false}),
        );
        assert_eq!(
            protect_imported_settings(&app, AppSettings::default()).optional_features,
            app.optional_features
        );
        let bytes = serde_json::to_vec(&AccountSettings::from(&app)).unwrap();
        let stored: AccountSettings = serde_json::from_slice(&bytes).unwrap();
        let restored = change(
            &stored.with_global(&GlobalSettings::from(&app)),
            serde_json::json!({"drive":true}),
        );
        assert!(restored.optional_features.drive);
        assert!(
            change(&restored, serde_json::json!({"driveSharing":true}))
                .optional_features
                .drive_sharing
        );
        for invalid in [
            serde_json::json!({"other":true}),
            serde_json::json!({"drive":null}),
            serde_json::json!(false),
        ] {
            assert!(
                shared::patch(&restored, &serde_json::json!({"optional_features":invalid}))
                    .is_err()
            );
        }
        assert!(!restored.optional_features.drive_sharing);
        assert!(!restored.optional_features.forum);
        assert!(legacy.optional_features.forum);
        assert!(
            !serde_json::to_value(GlobalSettings::from(&app))
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("optional_features")
        );
    }

    #[test]
    fn account_settings_keep_private_values_separate_from_device_settings() {
        let alice = AccountSettings {
            retention_days: 7,
            notification_preview: false,
            ..AccountSettings::default()
        };
        let bob = AccountSettings::default();
        let global = GlobalSettings {
            update_channel: None,
            update_mode: UpdateMode::default(),
            discovery_port: std::num::NonZeroU16::new(51000),
            minimize_to_tray: false,
            stay_signed_in: true,
            startup_verification: true,
            last_user: Some("alice".into()),
        };
        let alice_view = alice.with_global(&global);
        let bob_view = bob.with_global(&global);
        assert_eq!(alice_view.discovery_port.unwrap().get(), 51000);
        assert_eq!(alice_view.discovery_port, bob_view.discovery_port);
        assert_eq!(alice_view.retention_days, 7);
        assert_eq!(bob_view.retention_days, 0);
        assert!(!alice_view.notification_preview);
        assert!(bob_view.notification_preview);
        assert!(!alice_view.minimize_to_tray);
        assert!(!bob_view.minimize_to_tray);
        assert_eq!(alice_view.last_user.as_deref(), Some("alice"));
        assert!(redact_login_owner(alice_view).last_user.is_none());
    }

    #[test]
    fn renderer_cannot_choose_saved_login_owner() {
        let previous = AppSettings {
            last_user: Some("alice".into()),
            ..AppSettings::default()
        };
        let forged = AppSettings {
            last_user: Some("bob".into()),
            ..AppSettings::default()
        };
        let (kept, clear) = preserve_login_bookkeeping(forged.clone(), &previous);
        assert_eq!(kept.last_user.as_deref(), Some("alice"));
        assert!(clear.is_none());
        let (disabled, clear) = preserve_login_bookkeeping(
            AppSettings {
                stay_signed_in: false,
                ..forged
            },
            &previous,
        );
        assert!(disabled.last_user.is_none());
        assert_eq!(clear.as_deref(), Some("alice"));
    }

    #[test]
    fn account_settings_persist_separately_and_legacy_global_fields_are_ignored() {
        let root = tempfile::tempdir().unwrap();
        let alice_path = config_store::account_path(root.path(), "alice", SETTINGS_FILE).unwrap();
        let bob_path = config_store::account_path(root.path(), "bob", SETTINGS_FILE).unwrap();
        let alice = AccountSettings {
            download_dir: "/Alice/private".into(),
            retention_days: 5,
            ..AccountSettings::default()
        };
        config_store::write_account(&alice_path, &alice).unwrap();
        let loaded: AccountSettings = config_store::read_account(&alice_path).unwrap();
        let other: AccountSettings = config_store::read_account(&bob_path).unwrap();
        assert_eq!(loaded.download_dir, "/Alice/private");
        assert_eq!(loaded.retention_days, 5);
        assert!(other.download_dir.is_empty());
        assert_eq!(other.retention_days, 0);
        let old_global = r#"{"stay_signed_in":false,"last_user":"alice","download_dir":"/leaked","retention_days":30}"#;
        let global: GlobalSettings = serde_json::from_str(old_global).unwrap();
        assert!(!global.stay_signed_in);
        assert_eq!(
            AccountSettings::default()
                .with_global(&global)
                .retention_days,
            0
        );
    }

    #[test]
    fn active_runtime_switches_preferences_and_clears_them_on_sign_out() {
        let root = tempfile::tempdir().unwrap();
        let alice = config_store::account_path(root.path(), "alice", SETTINGS_FILE).unwrap();
        let bob = config_store::account_path(root.path(), "bob", SETTINGS_FILE).unwrap();
        config_store::write_account(
            &alice,
            &AccountSettings {
                retention_days: 7,
                notifications: false,
                ..AccountSettings::default()
            },
        )
        .unwrap();
        config_store::write_account(
            &bob,
            &AccountSettings {
                retention_days: 30,
                notifications: true,
                ..AccountSettings::default()
            },
        )
        .unwrap();
        let state = SettingsState::default();
        state.activate_at("alice", &alice).unwrap();
        assert_eq!(state.get().retention_days, 7);
        assert_eq!(state.active_retention(), Some(("alice".into(), 7)));
        assert!(!state.get().notifications);
        assert!(state.get_for_owner("bob").is_err());
        state.activate_at("bob", &bob).unwrap();
        assert_eq!(state.get().retention_days, 30);
        assert!(state.get().notifications);
        state.deactivate();
        assert_eq!(state.get().retention_days, 0);
        assert_eq!(state.active_retention(), None);
        assert!(state.get_for_owner("bob").is_err());
    }

    #[test]
    fn local_chat_preferences_are_bounded_private_and_backward_compatible() {
        let fresh = AccountSettings::default();
        assert_eq!(fresh.message_tone.as_ref(), "relay");
        assert_eq!(fresh.sound_profile, SoundProfile::Original);
        assert!(!fresh.send_sound && !fresh.save_sound);
        let legacy: AccountSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.message_tone.as_ref(), "");
        assert_eq!(legacy.sound_profile, SoundProfile::Classic);
        let old = AppSettings {
            retention_days: 1,
            ..Default::default()
        };
        assert_eq!(old.window_ms(), 86_400_000);
        let mut new = AppSettings {
            retention_seconds: 30,
            message_sound: false,
            sound_profile: SoundProfile::Quiet,
            send_sound: true,
            save_sound: true,
            message_tone: "data:audio/wav;base64,UklGRg==".into(),
            conversation_expiry: Arc::new([("account:a".into(), 60_000)].into()),
            ..Default::default()
        };
        assert!(requires_identity_verification(&new, &old));
        assert!(!requires_identity_verification(&old, &new));
        assert!(shared::changed(&old, &new).is_empty());
        let bytes = serde_json::to_vec(&AccountSettings::from(&new)).unwrap();
        let restored: AccountSettings = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.with_global(&GlobalSettings::from(&new)), new);
        new.validate_local().unwrap();
        for id in [
            "", "drop", "wood", "glass", "bloom", "pulse", "relay", "felt", "prism",
        ] {
            new.message_tone = id.into();
            new.validate_local().unwrap();
            let bytes = serde_json::to_vec(&AccountSettings::from(&new)).unwrap();
            let restored: AccountSettings = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(restored.message_tone.as_ref(), id);
        }
        new.message_tone = "unknown".into();
        assert!(new.validate_local().is_err());
        new.message_tone = "https://invalid/track.mp3".into();
        assert!(new.validate_local().is_err());
        new.message_tone = "".into();
        Arc::make_mut(&mut new.conversation_expiry).insert("account:a".into(), 1);
        assert!(new.validate_local().is_err());
        Arc::make_mut(&mut new.conversation_expiry).insert("account:a".into(), 60_000);
        new.remote_access_wake_lead_minutes = 181;
        assert!(new.validate_local().is_err());
    }

    #[test]
    fn old_settings_json_without_the_new_fields_loads_with_defaults() {
        // A settings.json written by a build BEFORE calls_enabled/ringtone existed must still
        // load — the missing fields fall back to their defaults rather than failing the whole
        // parse (which would silently reset every toggle). This is the forward-compat contract.
        let json = r#"{"minimize_to_tray":true,"notifications":false}"#;
        let s: AppSettings = serde_json::from_str(json).expect("loads with defaults");
        assert!(s.calls_enabled);
        assert_eq!(s.optional_features, OptionalFeatures::default());
        assert!(!s.optional_features.remote_control);
        assert_eq!(s.ringtone, "classic", "ringtone defaults to classic");
        assert!(s.minimize_to_tray);
        assert!(!s.notifications);
        assert_eq!(s.retention_days, 0);
        assert!(s.stay_signed_in);
        assert!(
            s.post_office_enabled,
            "existing accounts keep relay delivery enabled"
        );
        assert!(s.post_office_send_enabled);
        assert!(s.post_office_receive_enabled);
        assert!(!s.physical_lan_only);
        assert!(!s.bridge_discovery_enabled, "bridge discovery defaults off");
        assert_eq!(s.remote_access_schedule, RemoteAccessSchedule::default());
        assert!(!s.remote_access_wake_enabled);
        assert_eq!(
            s.remote_access_wake_lead_minutes,
            default_remote_access_wake_lead_minutes()
        );
        assert_eq!(
            serde_json::to_value(&s).unwrap()["origin_sharing_enabled"],
            serde_json::json!(false),
            "existing installations do not opt into origin disclosure"
        );
        assert!(s.bridge_hub_id.is_empty(), "no hub is pinned by default");
    }

    #[test]
    fn remote_capture_watch_observes_only_capture_policy_changes() {
        let state = SettingsState::default();
        state.0.lock().unwrap().owner = Some("owner".into());
        assert!(state.remote_capture_policy("other").is_err());
        let (schedule, keep_awake, mut watch) = state.remote_capture_policy("owner").unwrap();
        assert_eq!(schedule, RemoteAccessSchedule::default());
        assert!(keep_awake);

        let mut next = state.get_for_owner("owner").unwrap();
        next.remote_access_wake_lead_minutes += 5;
        state.update_for_owner("owner", next.clone()).unwrap();
        assert!(!watch.has_changed().unwrap());

        next.remote_access_schedule.enabled = true;
        state.update_for_owner("owner", next.clone()).unwrap();
        assert!(watch.has_changed().unwrap());
        watch.borrow_and_update();
        assert_eq!(
            state.remote_capture_policy("owner").unwrap().0,
            next.remote_access_schedule
        );

        next.keep_awake_remote_access = false;
        state.update_for_owner("owner", next.clone()).unwrap();
        next.keep_awake_remote_access = true;
        state.update_for_owner("owner", next).unwrap();
        assert!(watch.has_changed().unwrap());
    }

    #[test]
    fn remote_access_schedule_without_day_selection_loads_with_weekday_defaults() {
        let json = r#"{
            "enabled": true,
            "workday_start_minutes": 600,
            "workday_end_minutes": 1200
        }"#;
        let schedule: RemoteAccessSchedule =
            serde_json::from_str(json).expect("loads with weekday defaults");
        assert!(schedule.enabled);
        assert_eq!(schedule.workday_start_minutes, 600);
        assert_eq!(schedule.workday_end_minutes, 1200);
        assert_eq!(
            schedule.active_weekdays,
            [false, true, true, true, true, true, false]
        );
    }

    #[test]
    fn origin_sharing_is_owner_scoped_and_survives_restart() {
        let root = tempfile::tempdir().unwrap();
        let alice_path = config_store::account_path(root.path(), "alice", SETTINGS_FILE).unwrap();
        let bob_path = config_store::account_path(root.path(), "bob", SETTINGS_FILE).unwrap();
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "origin_sharing_enabled": true
        }))
        .unwrap();
        config_store::write_account(&alice_path, &AccountSettings::from(&settings)).unwrap();
        let state = SettingsState::default();
        state.activate_at("alice", &alice_path).unwrap();
        assert_eq!(
            serde_json::to_value(state.get()).unwrap()["origin_sharing_enabled"],
            serde_json::json!(true)
        );
        state.activate_at("bob", &bob_path).unwrap();
        assert_eq!(
            serde_json::to_value(state.get()).unwrap()["origin_sharing_enabled"],
            serde_json::json!(false)
        );
        state.activate_at("alice", &alice_path).unwrap();
        assert_eq!(
            serde_json::to_value(state.get()).unwrap()["origin_sharing_enabled"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn post_office_preference_is_account_scoped_and_persistent() {
        let root = tempfile::tempdir().unwrap();
        let alice_path = config_store::account_path(root.path(), "alice", SETTINGS_FILE).unwrap();
        let bob_path = config_store::account_path(root.path(), "bob", SETTINGS_FILE).unwrap();
        let alice = AccountSettings {
            post_office_enabled: false,
            post_office_send_enabled: false,
            post_office_receive_enabled: true,
            physical_lan_only: true,
            bridge_discovery_enabled: true,
            bridge_hub_id: "0123456789abcdef0123456789abcdef".into(),
            call_turn_office: "a".repeat(32),
            alternate_turn_office: "b".repeat(32),
            ..AccountSettings::default()
        };
        config_store::write_account(&alice_path, &alice).unwrap();
        let saved: AccountSettings = config_store::read_account(&alice_path).unwrap();
        let other: AccountSettings = config_store::read_account(&bob_path).unwrap();
        assert!(!saved.post_office_enabled);
        assert!(!saved.post_office_send_enabled);
        assert!(saved.post_office_receive_enabled);
        assert!(saved.physical_lan_only);
        assert!(saved.bridge_discovery_enabled);
        assert_eq!(saved.bridge_hub_id, "0123456789abcdef0123456789abcdef");
        assert!(other.post_office_enabled);
        assert!(!other.bridge_discovery_enabled);
        assert!(other.bridge_hub_id.is_empty());
        assert!(other.call_turn_office.is_empty());
        assert!(other.alternate_turn_office.is_empty());
        assert_eq!(saved.alternate_turn_office, "b".repeat(32));
        let mut duplicate = saved.with_global(&GlobalSettings::default());
        duplicate.alternate_turn_office = "A".repeat(32);
        assert!(
            normalize_settings(duplicate)
                .unwrap()
                .alternate_turn_office
                .is_empty()
        );
        let local = saved.with_global(&GlobalSettings::default());
        assert_eq!(local.call_turn_office, "a".repeat(32));
        assert_eq!(
            protect_imported_settings(&local, AppSettings::default()).call_turn_office,
            local.call_turn_office
        );
        assert!(
            normalize_settings(AppSettings {
                call_turn_office: "bad".into(),
                ..local
            })
            .is_err()
        );
        assert!(
            !saved
                .with_global(&GlobalSettings::default())
                .post_office_enabled
        );
    }

    #[test]
    fn peer_mailbox_consent_is_local_and_off_for_legacy_profiles() {
        let old: AccountSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.peer_mailbox, Default::default());
        let mut current = AppSettings::default();
        current.peer_mailbox.host = true;
        current.peer_mailbox.clients = vec!["a".repeat(32)];
        let stored = serde_json::to_vec(&AccountSettings::from(&current)).unwrap();
        let saved: AccountSettings = serde_json::from_slice(&stored).unwrap();
        assert_eq!(
            saved.with_global(&GlobalSettings::default()).peer_mailbox,
            current.peer_mailbox
        );
        assert!(!shared::values(&current).contains_key("settings.peer_mailbox"));
        assert_eq!(
            protect_imported_settings(&AppSettings::default(), current).peer_mailbox,
            Default::default()
        );
    }

    #[test]
    fn network_assistance_is_device_local_and_survives_reopen() {
        let legacy: AccountSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.assistance, Default::default());
        let mut current = AppSettings::default();
        current.assistance.enabled = false;
        current.assistance.receive_files = false;
        current.assistance.sharers_only = true;
        let stored = serde_json::to_vec(&AccountSettings::from(&current)).unwrap();
        let saved: AccountSettings = serde_json::from_slice(&stored).unwrap();
        assert_eq!(
            saved.with_global(&GlobalSettings::default()).assistance,
            current.assistance
        );
        assert!(!shared::values(&current).contains_key("settings.assistance"));
        assert_eq!(
            protect_imported_settings(&current, AppSettings::default()).assistance,
            current.assistance
        );
    }

    #[test]
    fn group_voice_opus_defaults_on_and_preserves_local_compatibility_mode() {
        let legacy: AccountSettings = serde_json::from_str("{}").unwrap();
        let current = legacy.with_global(&GlobalSettings::default());
        assert!(current.group_voice_opus);
        assert!(
            serde_json::from_str::<AppSettings>("{}")
                .unwrap()
                .group_voice_opus
        );
        let next = shared::patch(&current, &serde_json::json!({"group_voice_opus":false})).unwrap();
        let next = shared::patch(&next, &serde_json::json!({"calls_enabled":false})).unwrap();
        assert!(!shared::values(&next).contains_key("settings.group_voice_opus"));
        assert!(!protect_imported_settings(&next, current).group_voice_opus);
        assert!(shared::patch(&next, &serde_json::json!({"group_voice_opus":"true"})).is_err());

        let root = tempfile::tempdir().unwrap();
        let path = config_store::account_path(root.path(), "alice", SETTINGS_FILE).unwrap();
        config_store::write_account(&path, &AccountSettings::from(&next)).unwrap();
        let saved: AccountSettings = config_store::read_account(&path).unwrap();
        assert!(
            !saved
                .with_global(&GlobalSettings::default())
                .group_voice_opus
        );
        let other = config_store::account_path(root.path(), "bob", SETTINGS_FILE).unwrap();
        assert!(
            config_store::read_account::<AccountSettings>(&other)
                .unwrap()
                .group_voice_opus
        );
    }

    #[test]
    fn voice_relay_consent_is_local_and_must_be_explicit() {
        let legacy: AccountSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.voice_relay, VoiceRelay::Off);
        let current = AppSettings::default();
        let next = shared::patch(&current, &serde_json::json!({"voice_relay":"auto"})).unwrap();
        assert_eq!(AccountSettings::from(&next).voice_relay, VoiceRelay::Auto);
        assert!(!shared::values(&next).contains_key("settings.voice_relay"));
        assert_eq!(
            protect_imported_settings(&current, next).voice_relay,
            VoiceRelay::Off
        );
        assert!(shared::patch(&current, &serde_json::json!({"voice_relay":"yes"})).is_err());
    }

    #[test]
    fn settings_round_trip_through_json_preserves_calls_and_ringtone() {
        let s = AppSettings {
            calls_enabled: true,
            ringtone: "marimba".to_string(),
            ..AppSettings::default()
        };
        let json = serde_json::to_string(&s).expect("serializes");
        let back: AppSettings = serde_json::from_str(&json).expect("deserializes");
        assert!(back.calls_enabled);
        assert_eq!(back.ringtone, "marimba");
    }

    #[test]
    fn muted_groups_are_local_account_settings_with_legacy_defaults() {
        let legacy: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(legacy.muted_groups.is_empty());
        let mut settings = AppSettings {
            muted_groups: vec!["group".into()],
            ..Default::default()
        };
        let account = AccountSettings::from(&settings);
        let encoded = serde_json::to_string(&account).unwrap();
        let restored: AccountSettings = serde_json::from_str(&encoded).unwrap();
        assert_eq!(
            restored
                .with_global(&GlobalSettings::default())
                .muted_groups,
            vec!["group"]
        );
        assert!(AccountSettings::default().muted_groups.is_empty());
        assert!(!shared::values(&settings).contains_key("settings.muted_groups"));
        settings.muted_groups = vec![String::new()];
        assert!(normalize_settings(settings).is_err());
    }

    #[test]
    fn the_default_ringtone_is_classic() {
        assert_eq!(AppSettings::default().ringtone, "classic");
        assert!(AppSettings::default().calls_enabled);
    }

    #[test]
    fn calls_default_on_but_preserve_saved_opt_out() {
        let account: AccountSettings = serde_json::from_str("{}").unwrap();
        assert!(account.calls_enabled);
        let saved = r#"{"calls_enabled":false}"#;
        assert!(
            !serde_json::from_str::<AccountSettings>(saved)
                .unwrap()
                .calls_enabled
        );
        assert!(
            !serde_json::from_str::<AppSettings>(saved)
                .unwrap()
                .calls_enabled
        );
    }

    #[test]
    fn old_settings_keep_balanced_privacy_behavior() {
        let old = r#"{"minimize_to_tray":true,"notifications":true}"#;
        let settings: AppSettings = serde_json::from_str(old).unwrap();
        assert_eq!(settings.privacy_level, PrivacyLevel::Balanced);
        assert!(settings.notification_preview);
        assert_eq!(settings.auto_lock_seconds, 0);
        assert!(!settings.lock_when_hidden);
        assert!(!settings.confirm_sensitive_copy);
        assert_eq!(settings.clipboard_clear_seconds, 0);
    }

    #[test]
    fn privacy_presets_apply_only_their_visible_controls() {
        let original = AppSettings {
            notifications: false,
            retention_days: 30,
            stay_signed_in: false,
            ..AppSettings::default()
        };
        let private = original.clone().with_privacy_level(PrivacyLevel::Private);
        assert!(!private.notifications);
        assert_eq!(private.retention_days, 30);
        assert!(!private.stay_signed_in);
        assert!(!private.notification_preview);
        assert_eq!(private.auto_lock_seconds, 600);
        assert!(!private.confirm_sensitive_copy);
        assert_eq!(private.clipboard_clear_seconds, 60);

        let strict = original.with_privacy_level(PrivacyLevel::Strict);
        assert_eq!(strict.auto_lock_seconds, 60);
        assert!(strict.lock_when_hidden);
        assert!(strict.confirm_sensitive_copy);
        assert_eq!(strict.clipboard_clear_seconds, 30);
    }
}
