//! Per-device translation preferences. Neither source text nor translations go to disk.
#[cfg(target_os = "macos")]
pub(crate) mod chrome;
mod google;
mod online;
pub(crate) mod relay;
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;
static WRITER: Mutex<()> = Mutex::new(());
use crate::{
    chat_commands::NodeState, commands::CommandError, config_store, contact_policy::valid_account,
    device_profile::DeviceProfile, state::AppState,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Direction {
    #[default]
    Both,
    Incoming,
    Outgoing,
}

#[derive(
    Clone, Copy, Default, Eq, PartialEq, Ord, PartialOrd, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider {
    #[default]
    System,
    Google,
    Relay,
    Relay2,
    Relay3,
    Relay4,
    Relay5,
    Relay6,
    Relay7,
    Relay8,
    Relay9,
    Relay10,
}
impl Provider {
    const RELAYS: [Self; 10] = [
        Self::Relay,
        Self::Relay2,
        Self::Relay3,
        Self::Relay4,
        Self::Relay5,
        Self::Relay6,
        Self::Relay7,
        Self::Relay8,
        Self::Relay9,
        Self::Relay10,
    ];
    fn relay_index(self) -> Option<usize> {
        Self::RELAYS.iter().position(|slot| *slot == self)
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    #[serde(default)]
    provider: Provider,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    compare: BTreeMap<Provider, u64>,
    enabled: bool,
    target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    draft_target: Option<String>,
    direction: Direction,
    // Legacy profiles only have preview. Showing the manual control never
    // authorizes background requests to an online service.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    manual_draft: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    history_limit: Option<usize>,
    preview: bool,
}
impl Policy {
    fn valid_policy(&self) -> bool {
        !(self.preview && self.manual_draft)
            && matches!(self.history_limit, None | Some(3 | 5 | 10 | 20))
            && valid_target(&self.target)
            && self.draft_target.as_deref().is_none_or(valid_target)
    }
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            provider: Provider::System,
            compare: BTreeMap::new(),
            enabled: false,
            target: "en".into(),
            draft_target: None,
            direction: Direction::Both,
            history_limit: None,
            manual_draft: false,
            preview: false,
        }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Preferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    selection_provider: Option<Provider>,
    #[serde(skip_serializing_if = "Option::is_none")]
    relay: Option<relay::Config>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    relays: BTreeMap<Provider, relay::Config>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    peers: BTreeSet<String>,
    defaults: Policy,
    overrides: BTreeMap<String, Policy>,
}
#[derive(serde::Serialize)]
pub(crate) struct Effective {
    selection_provider: Provider,
    relay: Option<relay::Config>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    relays: BTreeMap<Provider, relay::Config>,
    #[serde(flatten)]
    policy: Policy,
    inherited: bool,
    native_available: bool,
    device_defaults: Policy,
}
impl Preferences {
    fn config(&self, slot: Provider) -> Option<&relay::Config> {
        if slot == Provider::Relay {
            self.relay.as_ref()
        } else {
            self.relays.get(&slot)
        }
    }
    fn remember_selection(&mut self, choice: SelectionPreference) -> Result<(), CommandError> {
        if choice.provider.relay_index().is_some()
            && !self
                .config(choice.provider)
                .is_some_and(|config| Some(&config.revision) == choice.revision.as_ref())
        {
            return Err(CommandError::Authorization("Relay changed".into()));
        }
        self.selection_provider = (choice.provider != Provider::System).then_some(choice.provider);
        Ok(())
    }

    fn validate_revisions(
        &self,
        policy: &Policy,
        revisions: &BTreeMap<Provider, String>,
    ) -> Result<(), CommandError> {
        for slot in Provider::RELAYS {
            if (policy.provider == slot || policy.compare.contains_key(&slot))
                && self.config(slot).map(|c| &c.revision) != revisions.get(&slot)
            {
                return Err(CommandError::Authorization("Relay changed".into()));
            }
        }
        Ok(())
    }
}

fn valid_target(code: &str) -> bool {
    (2..=32).contains(&code.len())
        && code
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()))
}
fn valid_peer(peer: &str) -> bool {
    valid_account(peer)
        || peer.strip_prefix("group:").is_some_and(|id| {
            id.len() == 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}

fn update(
    settings: &mut Preferences,
    peer: String,
    mut policy: Option<Policy>,
    reset: bool,
) -> Result<Effective, CommandError> {
    let invalid = || CommandError::Validation("Invalid translation preference".into());
    if !settings.peers.iter().all(|id| valid_account(id))
        || !settings
            .overrides
            .iter()
            .all(|(id, p)| valid_peer(id) && p.valid_policy() && p.compare.len() <= 2)
        || !settings.defaults.compare.is_empty()
        || !settings.defaults.valid_policy()
        || settings.relay.as_ref().is_some_and(|c| !c.valid())
        || settings
            .relays
            .iter()
            .any(|(slot, c)| slot.relay_index().is_none() || *slot == Provider::Relay || !c.valid())
        || policy.as_ref().is_some_and(|p| !p.valid_policy())
        || (reset && policy.is_some())
    {
        return Err(invalid());
    }
    if let Some(next) = &mut policy {
        let previous = settings.overrides.get(&peer).unwrap_or(&settings.defaults);
        if previous.provider != next.provider {
            // Consent to local processing never carries over to network requests.
            next.enabled = false;
            next.preview = false;
            next.history_limit = None;
        }
        if next.provider.relay_index().is_none() {
            next.history_limit = None;
        }
        if !next.enabled || peer == "defaults" {
            next.compare.clear();
        }
        if next.compare.len() > 2
            || next.compare.contains_key(&next.provider)
            || next
                .compare
                .keys()
                .any(|s| s.relay_index().is_some() && settings.config(*s).is_none())
            || (next.compare.contains_key(&Provider::System) && !native::available())
        {
            return Err(invalid());
        }
        // Keep the existing per-service selection timestamps for profile compatibility.
        // Membership alone determines eligibility, just like the primary service.
        for (service, since) in &mut next.compare {
            *since = previous.compare.get(service).copied().unwrap_or_else(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64
            });
        }
        if next.provider.relay_index().is_some()
            && settings.config(next.provider).is_none()
            && (next.enabled || next.preview || next.history_limit.is_some())
        {
            return Err(invalid());
        }
        if next.provider != Provider::System {
            if let Some(code) = &next.draft_target {
                next.draft_target = match online::target(code) {
                    Some(code) => Some(code.into()),
                    None if previous.provider != next.provider => None,
                    None => return Err(invalid()),
                };
            }
            next.target = match online::target(&next.target) {
                Some(code) => code.into(),
                None if previous.provider != next.provider => "en".into(),
                None => return Err(invalid()),
            };
        }
    }
    for id in std::mem::take(&mut settings.peers) {
        settings.overrides.entry(id).or_insert(Policy {
            enabled: true,
            ..Policy::default()
        });
    }
    if peer == "defaults" && !reset {
        if let Some(p) = policy {
            settings.defaults = p;
        }
    } else if valid_peer(&peer) {
        if reset {
            settings.overrides.remove(&peer);
        }
        if let Some(p) = policy {
            settings.overrides.insert(peer.clone(), p);
        }
    } else {
        return Err(invalid());
    }
    if settings.overrides.len() > 2048 {
        return Err(invalid());
    }
    let local = settings.overrides.get(&peer);
    let mut device_defaults = settings.defaults.clone();
    // Device-wide context consent covers direct chats only. A group must
    // opt in locally, including after resetting its other preferences.
    if peer.starts_with("group:") {
        device_defaults.history_limit = None;
    }
    Ok(Effective {
        selection_provider: settings.selection_provider.unwrap_or_default(),
        relay: settings.relay.clone(),
        relays: settings.relays.clone(),
        policy: local.unwrap_or(&device_defaults).clone(),
        native_available: native::available(),
        device_defaults,
        inherited: peer != "defaults" && local.is_none(),
    })
}

#[derive(serde::Deserialize)]
pub(crate) struct SelectionPreference {
    provider: Provider,
    revision: Option<String>,
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn conversation_translation(
    auth: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
    owner: String,
    account: String,
    peer: String,
    policy: Option<Policy>,
    reset: Option<bool>,
    relay_revisions: Option<BTreeMap<Provider, String>>,
    selection: Option<SelectionPreference>,
) -> Result<Option<Effective>, CommandError> {
    let profile = DeviceProfile::capture(&auth, &node, &owner, account)?;
    tokio::task::spawn_blocking(move || {
        let path = profile.directory.join("english-translation.json");
        let _writer = WRITER
            .lock()
            .map_err(|_| CommandError::Internal("Translation settings unavailable".into()))?;
        let mut peers: Preferences = config_store::read_account_bounded(&path, MAX_SETTINGS_BYTES)?;
        if let Some(next) = policy
            .as_ref()
            .or_else(|| (reset == Some(true)).then_some(&peers.defaults))
        {
            peers.validate_revisions(next, &relay_revisions.unwrap_or_default())?;
        }
        let write = policy.is_some() || reset == Some(true) || selection.is_some();
        if let Some(choice) = selection {
            if peer != "defaults" || policy.is_some() || reset == Some(true) {
                return Err(CommandError::Validation(
                    "Invalid selection preference".into(),
                ));
            }
            peers.remember_selection(choice)?;
        }
        let value = update(&mut peers, peer, policy, reset.unwrap_or(false))?;
        let prepared = write
            .then_some(())
            .map(|_| config_store::prepare_account_write(&path, &peers))
            .transpose()?;
        profile.with_current(|| {
            if let Some(file) = prepared {
                file.commit_durable()?
            }
            Ok(Some(value))
        })
    })
    .await
    .map_err(|_| CommandError::Internal("Translation settings worker stopped".into()))?
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HistoryLine {
    #[serde(skip_serializing_if = "Option::is_none")]
    speaker: Option<u8>,
    outgoing: bool,
    text: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TranslationHistory {
    once: bool,
    outgoing: bool,
    lines: Vec<HistoryLine>,
}

impl TranslationHistory {
    fn allowed(&self, policy: &Policy, purpose: online::Purpose, group: bool) -> bool {
        use online::Purpose;
        let limit = match (self.once, purpose) {
            (true, Purpose::Manual) => 5,
            (false, Purpose::Manual | Purpose::Incoming | Purpose::Outgoing) => {
                policy.history_limit.unwrap_or(0)
            }
            _ => return false,
        };
        !self.lines.is_empty()
            && self.lines.len() <= limit
            && self.lines.iter().all(|line| {
                let valid_speaker = match (group, line.speaker) {
                    (false, None) => true,
                    (true, Some(id)) => id <= 21 && (id == 0) == line.outgoing,
                    _ => false,
                };
                valid_speaker
                    && !line.text.trim().is_empty()
                    && !line.text.contains('\0')
                    && line.text.chars().count() <= 500
            })
            && self
                .lines
                .iter()
                .map(|line| line.text.chars().count())
                .sum::<usize>()
                <= 3000
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct OnlineRequest {
    peer: String,
    purpose: online::Purpose,
    relay_revision: Option<String>,
    relay_slot: Option<Provider>,
    history: Option<TranslationHistory>,
}

impl OnlineRequest {
    fn valid_scope(&self) -> bool {
        match self.purpose {
            online::Purpose::Selection { .. } => self.peer == "defaults",
            _ => valid_peer(&self.peer),
        }
    }

    fn authorized(&self, policy: &Policy, provider: Provider, code: &str) -> bool {
        if let Some(history) = &self.history
            && (!valid_peer(&self.peer)
                || provider.relay_index().is_none()
                || !history.allowed(policy, self.purpose, self.peer.starts_with("group:")))
        {
            return false;
        }
        // A one-shot selection never inherits or modifies chat automation.
        match self.purpose {
            online::Purpose::Selection {
                provider: confirmed,
            } => {
                self.peer == "defaults"
                    && confirmed == provider
                    && provider != Provider::System
                    && online::target(code).is_some()
            }
            _ => online::authorized(policy, provider, code, self.purpose),
        }
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn translate_message(
    auth: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
    owner: String,
    account: String,
    text: String,
    target: String,
    mode: Option<u8>,
    online: Option<OnlineRequest>,
) -> Result<(i32, String), CommandError> {
    let profile = DeviceProfile::capture(&auth, &node, &owner, account)?;
    let mode = mode.unwrap_or(0);
    if mode > 2
        || !valid_target(&target)
        || (mode == 0 && text.is_empty())
        || text.len() > 16000
        || text.chars().count() > 4000
        || text.contains('\0')
    {
        return Err(CommandError::Validation("Invalid translation input".into()));
    }
    if let Some(request) = online {
        if mode == 1 {
            return profile.with_current(|| Ok((0, online::inventory())));
        }
        if mode != 0 || !request.valid_scope() {
            return Err(CommandError::Validation(
                "Invalid online translation".into(),
            ));
        }
        static GOOGLE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        static RELAYS: [tokio::sync::Semaphore; Provider::RELAYS.len()] =
            [const { tokio::sync::Semaphore::const_new(1) }; Provider::RELAYS.len()];
        let provider = match (request.relay_slot, &request.relay_revision) {
            (None, None) => Provider::Google,
            (slot, Some(_)) if slot.unwrap_or(Provider::Relay).relay_index().is_some() => {
                slot.unwrap_or(Provider::Relay)
            }
            _ => return Err(CommandError::Validation("Invalid relay".into())),
        };
        let slot = provider.relay_index().map_or(&GOOGLE, |i| &RELAYS[i]);
        let Ok(_permit) = slot.try_acquire() else {
            return Ok((3, String::new()));
        };
        // Re-read the effective permission at dispatch, including after queue waits.
        let (profile, target, credentials, history) = tokio::task::spawn_blocking(move || {
            let check = || {
                let _writer = WRITER.lock().map_err(|_| {
                    CommandError::Internal("Translation settings unavailable".into())
                })?;
                let mut settings = config_store::read_account_bounded(
                    &profile.directory.join("english-translation.json"),
                    MAX_SETTINGS_BYTES,
                )?;
                let effective = update(&mut settings, request.peer.clone(), None, false)?;
                if !request.authorized(&effective.policy, provider, &target) {
                    return Err(CommandError::Authorization(
                        "Online translation disabled".into(),
                    ));
                }
                match &request.relay_revision {
                    None => Ok(None),
                    Some(rev) => settings
                        .config(provider)
                        .filter(|r| &r.revision == rev)
                        .cloned()
                        .map(Some)
                        .ok_or_else(|| CommandError::Authorization("Relay changed".into())),
                }
            };
            let credentials = if let Some(config) = check()? {
                profile.with_current(|| Ok(()))?;
                if config.paused(provider, request.purpose) {
                    return Err(CommandError::Authorization("Retry relay manually".into()));
                }
                let key = config.read_key(&profile)?;
                if check()?.as_ref() != Some(&config) {
                    return Err(CommandError::Authorization("Relay changed".into()));
                }
                Some((config, key))
            } else {
                None
            };
            Ok((profile, target, credentials, request.history))
        })
        .await
        .map_err(|_| CommandError::Internal("Translation worker stopped".into()))??;
        profile.with_current(|| Ok(()))?;
        let result = match credentials {
            Some((config, key)) => {
                config
                    .message(provider, &key, &text, &target, history.as_ref())
                    .await
            }
            None => google::translate(&text, &target).await,
        };
        return profile.with_current(|| Ok(result));
    }
    let result = native::translate(text, target, mode, false).await;
    profile.with_current(|| Ok(result))
}

#[cfg(not(target_os = "macos"))]
mod native {
    pub(super) fn available() -> bool {
        false
    }
    pub(super) async fn translate(_: String, _: String, _: u8, _: bool) -> (i32, String) {
        (3, String::new())
    }
}

#[cfg(target_os = "macos")]
pub(crate) async fn translate_selection(text: String, target: String, mode: u8) -> (i32, String) {
    native::translate(text, target, mode, true).await
}

#[cfg(target_os = "macos")]
mod native {
    use std::{
        ffi::{CStr, CString, c_char},
        sync::Mutex,
        time::Duration,
    };
    use tokio::sync::oneshot;
    type Callback = extern "C" fn(u64, *const c_char, i32);
    unsafe extern "C" {
        fn mesh_translation_available() -> bool;
        fn mesh_translate(
            id: u64,
            text: *const c_char,
            target: *const c_char,
            mode: u8,
            selection: bool,
            callback: Callback,
        );
    }
    type Reply = oneshot::Sender<(i32, String)>;
    static ACTIVE: Mutex<(u64, Option<Reply>)> = Mutex::new((0, None));

    pub(super) fn available() -> bool {
        // SAFETY: only call Swift on supported systems. No borrowed state.
        objc2::available!(macos = 15.0) && unsafe { mesh_translation_available() }
    }

    extern "C" fn complete(id: u64, value: *const c_char, status: i32) {
        let Ok(mut slot) = ACTIVE.lock() else { return };
        if slot.0 != id {
            return;
        }
        if let Some(reply) = slot.1.take() {
            // SAFETY: Swift lends this nul-terminated string until callback return.
            let text = if value.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(value) }
                    .to_string_lossy()
                    .into_owned()
            };
            let _ = reply.send((status, text));
        }
    }

    pub(super) async fn translate(
        text: String,
        target: String,
        mode: u8,
        selection: bool,
    ) -> (i32, String) {
        let (true, Ok(input), Ok(target)) = (available(), CString::new(text), CString::new(target))
        else {
            return (3, String::new());
        };
        let (tx, rx) = oneshot::channel();
        // Swift owns the single slot until completion or its deadline, even if
        // the WebView drops its receiver. Never hold a session guard across await.
        let id = {
            let Ok(mut slot) = ACTIVE.lock() else {
                return (3, String::new());
            };
            if slot.1.is_some() {
                return (3, String::new());
            }
            slot.0 = slot.0.wrapping_add(1);
            slot.1 = Some(tx);
            slot.0
        };
        // SAFETY: Swift copies the input before dispatching to the main actor.
        unsafe {
            mesh_translate(
                id,
                input.as_ptr(),
                target.as_ptr(),
                mode,
                selection,
                complete,
            )
        }
        tokio::time::timeout(Duration::from_secs(if mode == 2 { 302 } else { 17 }), rx)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or((3, String::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn linked_bridge_matches_system_availability() {
        assert_eq!(native::available(), objc2::available!(macos = 15.0));
    }
    #[test]
    fn history_requires_direct_primary_relay_permission_and_bounded_text() {
        let mut request: OnlineRequest = serde_json::from_value(serde_json::json!({
            "peer":"a".repeat(32), "purpose":"incoming", "relay_revision":"v1",
            "history":{"once":false,"outgoing":false,"lines":[{"outgoing":true,"text":"Ready?"}]}
        }))
        .unwrap();
        let mut policy = Policy {
            provider: Provider::Relay,
            enabled: true,
            ..Policy::default()
        };
        let allowed = |r: &OnlineRequest, p: &Policy| r.authorized(p, p.provider, &p.target);
        assert!(!allowed(&request, &policy));
        policy.history_limit = Some(5);
        assert!(allowed(&request, &policy));
        request.purpose = online::Purpose::DraftOnce;
        assert!(!allowed(&request, &policy));
        policy.history_limit = None;
        request.purpose = online::Purpose::Manual;
        request.history.as_mut().unwrap().once = true;
        assert!(allowed(&request, &policy));
        policy.provider = Provider::Google;
        assert!(!allowed(&request, &policy));
        policy.provider = Provider::Relay;
        request.history.as_mut().unwrap().lines[0].text = "x".repeat(501);
        assert!(!allowed(&request, &policy));
        request.history.as_mut().unwrap().lines[0].text = "ok".into();
        request.peer = format!("group:{}", "a".repeat(64));
        assert!(!allowed(&request, &policy));
    }

    #[test]
    fn group_history_is_per_group_and_never_inherited() {
        let group = format!("group:{}", "a".repeat(64));
        let mut prefs: Preferences = serde_json::from_value(serde_json::json!({
            "relay":{"endpoint":"https://example.org/v1/chat/completions","model":"demo","revision":"a".repeat(32)},
            "defaults":{"provider":"relay","enabled":true,"target":"en","direction":"both","preview":false,"history_limit":10}
        })).unwrap();
        let inherited = update(&mut prefs, group.clone(), None, false).unwrap();
        assert_eq!(inherited.device_defaults.history_limit, None);
        assert_eq!(inherited.policy.history_limit, None);
        let mut request: OnlineRequest = serde_json::from_value(serde_json::json!({
            "peer":group, "purpose":"incoming", "relay_revision":"a".repeat(32),
            "history":{"once":false,"outgoing":false,"lines":[{"outgoing":false,"speaker":2,"text":"Ready?"}]}
        })).unwrap();
        let allowed = |r: &OnlineRequest, p: &Policy| r.authorized(p, Provider::Relay, "en");
        assert!(!allowed(&request, &inherited.policy));
        let mut policy = inherited.policy;
        policy.history_limit = Some(3);
        let local = update(&mut prefs, group.clone(), Some(policy), false).unwrap();
        assert!(allowed(&request, &local.policy));
        let mut prefs: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert!(allowed(
            &request,
            &update(&mut prefs, group.clone(), None, false)
                .unwrap()
                .policy
        ));
        assert_eq!(
            update(&mut prefs, format!("group:{}", "b".repeat(64)), None, false)
                .unwrap()
                .policy
                .history_limit,
            None
        );
        let reset = update(&mut prefs, group, None, true).unwrap();
        assert!(!allowed(&request, &reset.policy));
        assert_eq!(prefs.defaults.history_limit, Some(10));
        request.history.as_mut().unwrap().once = true;
        request.purpose = online::Purpose::Manual;
        assert!(allowed(&request, &reset.policy));
        request.history.as_mut().unwrap().lines[0].speaker = Some(0);
        assert!(!allowed(&request, &reset.policy));
    }

    #[test]
    fn selection_is_one_shot_and_bound_to_the_displayed_provider() {
        let mut request: OnlineRequest = serde_json::from_str(
            r#"{"peer":"defaults","purpose":{"selection":{"provider":"relay2"}},"relay_slot":"relay2","relay_revision":"v1"}"#,
        ).unwrap();
        let policy = Policy::default();
        assert!(request.valid_scope());
        assert!(request.authorized(&policy, Provider::Relay2, "zh-Hans"));
        assert!(!request.authorized(&policy, Provider::Relay2, "unknown"));
        assert!(!request.authorized(&policy, Provider::Google, "en"));
        assert!(!request.authorized(&policy, Provider::Relay, "en"));
        request.peer = "a".repeat(32);
        assert!(!request.valid_scope());
        request.peer = "defaults".into();
        request.purpose = online::Purpose::Manual;
        assert!(!request.valid_scope());
    }

    #[test]
    fn online_requires_explicit_conversation_policy_and_matching_purpose() {
        use online::Purpose::*;
        let mut prefs = Preferences::default();
        let id = "b".repeat(32);
        let mut policy: Policy = serde_json::from_str(
            r#"{"enabled":true,"preview":true,"target":"en","direction":"incoming"}"#,
        )
        .unwrap();
        assert!(!online::authorized(&policy, Provider::Google, "en", Manual));
        policy.provider = Provider::Google;
        let mut enabled = update(&mut prefs, id.clone(), Some(policy), false)
            .unwrap()
            .policy;
        assert!(!enabled.enabled && !enabled.preview);
        assert!(online::authorized(&enabled, Provider::Google, "en", Manual));
        enabled.enabled = true;
        update(&mut prefs, id.clone(), Some(enabled), false).unwrap();
        let p = update(&mut prefs, id.clone(), None, false).unwrap().policy;
        assert!(online::authorized(&p, Provider::Google, "en", Incoming));
        assert!(!online::authorized(&p, Provider::Google, "en", Outgoing));
        assert!(!online::authorized(&p, Provider::Google, "en", Draft));
        assert!(!online::authorized(&p, Provider::Google, "ja", Manual));
        assert!(!online::authorized(
            &update(&mut prefs, id, None, true).unwrap().policy,
            Provider::Google,
            "en",
            Manual
        ));
    }
    #[test]
    fn comparisons_are_peer_scoped_and_cover_visible_history_but_never_drafts() {
        use online::Purpose::*;
        let mut prefs = Preferences::default();
        let peer = "a".repeat(32);
        let mut p = Policy {
            enabled: true,
            preview: true,
            direction: Direction::Incoming,
            ..Default::default()
        };
        p.compare.insert(Provider::Google, 1);
        let p = update(&mut prefs, peer.clone(), Some(p), false)
            .unwrap()
            .policy;
        let since = p.compare[&Provider::Google];
        assert!(since > 1);
        let parallel = |outgoing| Parallel {
            primary: Provider::System,
            outgoing,
        };
        let allowed = |p: &Policy, purpose| online::authorized(p, Provider::Google, "en", purpose);
        assert!(allowed(&p, parallel(false)));
        let reopened = update(&mut prefs, peer.clone(), None, false)
            .unwrap()
            .policy;
        assert!(allowed(&reopened, parallel(false)));
        assert!(!allowed(&p, parallel(true)));
        assert!(!allowed(&p, Draft));
        assert!(!allowed(&p, Manual));
        let other = update(&mut prefs, "b".repeat(32), None, false)
            .unwrap()
            .policy;
        assert!(!allowed(&other, parallel(false)));
        assert!(allowed(
            &other,
            Compare {
                primary: Provider::System,
                provider: Provider::Google
            }
        ));
        assert!(!allowed(
            &other,
            Compare {
                primary: Provider::System,
                provider: Provider::Relay
            }
        ));
        let mut p = p;
        p.enabled = false;
        let off = update(&mut prefs, peer, Some(p), false).unwrap().policy;
        assert!(off.compare.is_empty());
        assert!(!allowed(&off, parallel(false)));
    }
    #[test]
    fn draft_modes_preserve_old_profiles_and_never_grant_preview_for_manual() {
        use online::Purpose::*;
        for preview in [true, false] {
            let legacy: Policy = serde_json::from_value(serde_json::json!({
                "enabled":true,"preview":preview,"target":"en","direction":"both"
            }))
            .unwrap();
            assert_eq!(legacy.preview, preview);
            assert!(!legacy.manual_draft);
        }
        let mut prefs = Preferences::default();
        let peer = "d".repeat(32);
        let manual = Policy {
            provider: Provider::Google,
            manual_draft: true,
            ..Default::default()
        };
        update(&mut prefs, "defaults".into(), Some(manual.clone()), false).unwrap();
        let mut saved: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        let inherited = update(&mut saved, peer.clone(), None, false)
            .unwrap()
            .policy;
        assert!(inherited.manual_draft);
        assert!(!online::authorized(
            &inherited,
            Provider::Google,
            "en",
            Draft
        ));
        assert!(online::authorized(
            &inherited,
            Provider::Google,
            "en",
            DraftOnce
        ));
        assert!(
            update(
                &mut saved,
                peer.clone(),
                Some(Policy {
                    preview: true,
                    ..manual.clone()
                }),
                false
            )
            .is_err()
        );
        let off = update(
            &mut saved,
            peer.clone(),
            Some(Policy {
                manual_draft: false,
                ..manual
            }),
            false,
        )
        .unwrap()
        .policy;
        assert!(!off.manual_draft && !off.preview);
        assert!(
            update(&mut saved, peer, None, true)
                .unwrap()
                .policy
                .manual_draft
        );
    }

    #[test]
    fn explicit_draft_is_scoped_to_the_primary_and_its_input_language() {
        use online::Purpose::*;
        let mut prefs = Preferences::default();
        let mut policy = Policy {
            provider: Provider::Google,
            target: "zh".into(),
            draft_target: Some("en".into()),
            ..Default::default()
        };
        let peer = "b".repeat(32);
        update(&mut prefs, peer.clone(), Some(policy.clone()), false).unwrap();
        let mut saved: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        let current = update(&mut saved, peer.clone(), None, false)
            .unwrap()
            .policy;
        assert!(online::authorized(
            &current,
            Provider::Google,
            "en",
            DraftOnce
        ));
        assert!(!online::authorized(&current, Provider::Google, "en", Draft));
        assert!(!online::authorized(
            &current,
            Provider::Google,
            "zh-CN",
            DraftOnce
        ));
        assert!(!online::authorized(
            &current,
            Provider::Google,
            "en",
            Manual
        ));
        assert!(!online::authorized(
            &current,
            Provider::Relay,
            "en",
            DraftOnce
        ));
        policy.draft_target = Some("bad".into());
        assert!(update(&mut saved, peer.clone(), Some(policy.clone()), false).is_err());
        policy.draft_target = None;
        policy.preview = true;
        let following = update(&mut saved, peer, Some(policy), false)
            .unwrap()
            .policy;
        assert!(online::authorized(
            &following,
            Provider::Google,
            "zh-CN",
            Draft
        ));
    }

    #[test]
    fn full_comparison_preferences_fit_the_read_budget() {
        let mut prefs = Preferences::default();
        for id in 0..2048 {
            let mut policy = Policy {
                enabled: true,
                manual_draft: true,
                target: "a".repeat(32),
                draft_target: Some("b".repeat(32)),
                ..Default::default()
            };
            policy.provider = Provider::Relay8;
            policy.compare.insert(Provider::Relay9, u64::MAX);
            policy.compare.insert(Provider::Relay10, u64::MAX);
            prefs.overrides.insert(format!("group:{id:064x}"), policy);
        }
        // Reserve room for ten URLs, labels, model IDs and revisions.
        assert!(
            serde_json::to_vec_pretty(&prefs).unwrap().len() + 10 * 2048
                < MAX_SETTINGS_BYTES as usize
        );
    }
    #[test]
    fn preferences_reopen_and_isolate_peers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("translation.json");

        let id = "a".repeat(32);
        let mut prefs: Preferences =
            serde_json::from_value(serde_json::json!({"peers":[id]})).unwrap();
        let policy = Policy {
            target: "ja".into(),
            ..Policy::default()
        };
        update(&mut prefs, "defaults".into(), Some(policy), false).unwrap();
        assert!(prefs.selection_provider.is_none());
        prefs
            .remember_selection(SelectionPreference {
                provider: Provider::Google,
                revision: None,
            })
            .unwrap();
        assert!(
            prefs
                .remember_selection(SelectionPreference {
                    provider: Provider::Relay2,
                    revision: None
                })
                .is_err()
        );
        config_store::prepare_account_write(&path, &prefs)
            .unwrap()
            .commit_durable()
            .unwrap();
        let mut restored = config_store::read_account_bounded(&path, MAX_SETTINGS_BYTES).unwrap();
        let old = update(&mut restored, id.clone(), None, false).unwrap();
        assert!(old.selection_provider == Provider::Google);
        assert!(old.policy.provider == Provider::System);
        restored
            .remember_selection(SelectionPreference {
                provider: Provider::System,
                revision: None,
            })
            .unwrap();
        assert!(restored.selection_provider.is_none());
        assert!(old.policy.enabled && !old.inherited);
        assert_eq!(old.policy.target, "en");
        let group = format!("group:{id}{id}");
        assert!(
            update(&mut restored, group.clone(), None, false)
                .unwrap()
                .inherited
        );
        update(&mut restored, group, Some(old.policy), false).unwrap();
        assert_eq!(
            update(&mut restored, id, None, true).unwrap().policy.target,
            "ja"
        );
        assert!(update(&mut restored, "../".into(), None, false).is_err());
        assert!(!valid_target("en\0"));
    }
}
