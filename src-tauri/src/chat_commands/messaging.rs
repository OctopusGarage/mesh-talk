use super::{HistoryItem, NodeState, parse_channel_id, parse_event_id};
use crate::{commands::CommandError, runtime_admission::RuntimeAdmission, state::AppState};
use serde::Serialize;
use tauri::Manager;

#[tauri::command]
pub async fn send_dm(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    recipient: String,
    text: String,
    reply_to: Option<String>,
) -> Result<(), CommandError> {
    let result = async {
        let admission = RuntimeAdmission::capture_current(&app, &state)?;
        admission
            .detached(move |runtime, admission| {
                Box::pin(async move {
                    // Snapshot the node handle, then release the state lock before the .await send.
                    let node = runtime.handle();
                    let reply = match reply_to {
                        Some(h) => Some(parse_event_id(&h)?),
                        None => None,
                    };
                    node.send_dm_reply_if(&recipient, text.as_bytes(), reply, |commit| {
                        admission.authorize_accept(runtime, commit)
                    })
                    .await
                    .map_err(CommandError::from)
                })
            })
            .await
    }
    .await;
    if result.is_err() {
        mesh_talk_core::transport::diagnostics::note_send_request_error();
    }
    result
}

/// A short-lived local upload hint. No media statistics cross IPC.
#[tauri::command]
pub async fn report_call_pressure(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    congested: bool,
    upload_kib: Option<u32>,
) -> Result<(), CommandError> {
    RuntimeAdmission::capture(&app, &state, &owner)?
        .with_runtime(|runtime| {
            let node = runtime.handle();
            if let (true, Some(rate)) = (congested, upload_kib) {
                node.set_call_upload_limit(Some(rate));
            } else {
                node.report_call_pressure(congested);
            }
            Ok(())
        })
        .await
}

/// Site-managed WebRTC endpoints, read on demand for an authenticated call.
#[tauri::command]
pub async fn call_ice_servers(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    settings: tauri::State<'_, crate::settings::SettingsState>,
    owner: String,
) -> Result<Vec<CallIceServer>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let revision = app.app_lock().authorization_revision()?;
    let path = std::env::var_os("MESH_TALK_CALL_ICE_CONFIG");
    let office = std::env::var_os("MESH_TALK_CALL_TURN_OFFICE");
    let use_preference = path.is_none() && office.is_none();
    let node = admission
        .with_runtime(|runtime| {
            let config = settings.get_for_owner(admission.lease().owner())?;
            if !config.calls_enabled || config.physical_lan_only {
                return Ok(None);
            }
            Ok(Some((runtime.handle(), preferred_call_office(&config))))
        })
        .await?;
    let Some((node, preferred)) = node else {
        return Ok(Vec::new());
    };
    let office = if use_preference {
        let Some((id, _)) = &preferred else {
            return Ok(Vec::new());
        };
        Some(std::ffi::OsString::from(id))
    } else {
        office
    };
    let servers = match (path, office) {
        (Some(path), None) => {
            // The renderer cannot select a path or request arbitrary files.
            tauri::async_runtime::spawn_blocking(move || {
                use std::io::Read;
                let mut options = std::fs::OpenOptions::new();
                options.read(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.custom_flags(libc::O_NONBLOCK);
                }
                let file = options.open(path).map_err(|_| invalid_ice_config())?;
                if !file.metadata().map_err(|_| invalid_ice_config())?.is_file() {
                    return Err(invalid_ice_config());
                }
                let mut raw = String::new();
                file.take(8193)
                    .read_to_string(&mut raw)
                    .map_err(|_| invalid_ice_config())?;
                parse_call_ice_servers(&raw)
            })
            .await
            .map_err(|_| invalid_ice_config())??
        }
        (None, Some(office)) => {
            let (office, hint) =
                parse_turn_office(office.to_str().ok_or_else(invalid_ice_config)?)?;
            if let Some(endpoint) = hint {
                let configuration = settings.inner().clone();
                admission
                    .clone()
                    .detached(move |runtime, admission| {
                        Box::pin(async move {
                            // A site hint sends only a discovery nonce. The SDK still requires
                            // the configured office identity and its authenticated listener.
                            let _ = runtime
                                .probe_endpoint_if(endpoint, |commit| {
                                    admission
                                        .checked_at_lock_revision(runtime, revision, || {
                                            let current = configuration
                                                .get_for_owner(admission.lease().owner())?;
                                            if !current.calls_enabled || current.physical_lan_only {
                                                return Err(CommandError::Authorization(
                                                    "Site discovery unavailable".into(),
                                                ));
                                            }
                                            Ok(commit())
                                        })
                                        .map_err(|e| {
                                            std::io::Error::new(
                                                std::io::ErrorKind::PermissionDenied,
                                                e.to_string(),
                                            )
                                        })?
                                })
                                .await;
                            Ok(())
                        })
                    })
                    .await?;
            }
            if let Some((_, alternate)) = preferred.as_ref().filter(|_| use_preference) {
                // One setup budget, no polling. ICE checks the actual candidate
                // pairs, so a responsive issuer with a blocked relay cannot win by itself.
                let fetch = |id: String| {
                    let node = node.clone();
                    async move {
                        if id.is_empty() {
                            return None;
                        }
                        tokio::time::timeout(
                            std::time::Duration::from_secs(3),
                            node.call_turn_credentials(&id),
                        )
                        .await
                        .ok()
                        .flatten()
                    }
                };
                let (primary, secondary) =
                    tokio::join!(fetch(office.to_owned()), fetch(alternate.clone()));
                available_ice_servers([primary, secondary])
            } else {
                match node.call_turn_credentials(office).await {
                    Some(raw) => parse_call_ice_servers(&raw)?,
                    None => Vec::new(),
                }
            }
        }
        _ => return Err(invalid_ice_config()),
    };
    admission
        .with_runtime(|runtime| {
            let config = settings.get_for_owner(admission.lease().owner())?;
            if !std::sync::Arc::ptr_eq(&node, &runtime.handle())
                || !config.calls_enabled
                || config.physical_lan_only
                || (use_preference && preferred_call_office(&config) != preferred)
            {
                return Err(CommandError::Authorization(
                    "Call configuration is unavailable".into(),
                ));
            }
            app.app_lock()
                .with_unchanged_revision(revision, || Ok(servers))
        })
        .await
}

fn available_ice_servers(replies: [Option<String>; 2]) -> Vec<CallIceServer> {
    replies
        .into_iter()
        .flatten()
        .filter_map(|raw| parse_call_ice_servers(&raw).ok())
        .flat_map(|servers| servers.into_iter().take(2))
        .collect()
}

fn preferred_call_office(config: &crate::settings::AppSettings) -> Option<(String, String)> {
    (config.calls_enabled
        && !config.physical_lan_only
        && config.post_office_enabled
        && config.post_office_send_enabled
        && !config.call_turn_office.is_empty())
    .then(|| {
        (
            config.call_turn_office.clone(),
            config.alternate_turn_office.clone(),
        )
    })
}

#[derive(serde::Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CallIceServer {
    urls: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential: Option<String>,
}

pub(super) fn parse_turn_office(
    value: &str,
) -> Result<(&str, Option<std::net::SocketAddr>), CommandError> {
    let (office, address) = match value.split_once('@') {
        Some((id, hint)) => {
            let address: std::net::SocketAddr = hint.parse().map_err(|_| invalid_ice_config())?;
            if address.port() == 0
                || address.ip().is_unspecified()
                || address.ip().is_multicast()
                || address.ip() == std::net::Ipv4Addr::BROADCAST
            {
                return Err(invalid_ice_config());
            }
            (id, Some(address))
        }
        None => (value, None),
    };
    if office.len() != 32
        || !office
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(invalid_ice_config());
    }
    Ok((office, address))
}

fn invalid_ice_config() -> CommandError {
    CommandError::InvalidInput("Invalid site call ICE configuration".into())
}

fn parse_call_ice_servers(raw: &str) -> Result<Vec<CallIceServer>, CommandError> {
    if raw.len() > 8192 {
        return Err(invalid_ice_config());
    }
    let servers: Vec<CallIceServer> =
        serde_json::from_str(raw).map_err(|_| invalid_ice_config())?;
    if servers.len() > 4 {
        return Err(invalid_ice_config());
    }
    for server in &servers {
        if !(1..=4).contains(&server.urls.len()) {
            return Err(invalid_ice_config());
        }
        for url in &server.urls {
            let (scheme, address) = url.split_once(':').ok_or_else(invalid_ice_config)?;
            if !matches!(scheme, "stun" | "turn" | "turns")
                || address.is_empty()
                || address.contains(['/', '@', '#'])
                || address.chars().any(char::is_whitespace)
                || (scheme != "stun"
                    && [server.username.as_deref(), server.credential.as_deref()]
                        .iter()
                        .any(|value| value.is_none_or(str::is_empty)))
            {
                return Err(invalid_ice_config());
            }
        }
    }
    Ok(servers)
}

/// Send an opaque WebRTC call signal (SDP offer/answer / "bye") to a specific device
/// `target` (a peer user_id). Ephemeral and device-addressed — never logged, never an
/// account fan-out. Errors if the peer is offline/unknown (a live call needs both online).
#[tauri::command]
pub async fn send_call_signal(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    target: String,
    payload: String,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&app, &state)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let node = runtime.handle();
                node.send_call_signal_if(&target, payload.as_bytes(), |commit| {
                    admission.authorize_accept(runtime, commit)
                })
                .await
                .map_err(CommandError::from)
            })
        })
        .await
}

#[tauri::command]
pub async fn group_voice_media_grant(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    settings: tauri::State<'_, crate::settings::SettingsState>,
    owner: String,
    group: String,
    grant: mesh_talk_core::node::MeetingMediaGrant,
) -> Result<(String, u16), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let group = parse_channel_id(&group)?;
    let lock = app.app_lock().subscribe_authorization()?;
    let automatic =
        settings.get_for_owner(&owner)?.voice_relay == crate::settings::VoiceRelay::Auto;
    let power_ok = if automatic {
        tokio::task::spawn_blocking(crate::network_cost::relay_power_ok)
            .await
            .unwrap_or(false)
    } else {
        false
    };
    admission
        .with_runtime(|runtime| {
            let prefs = settings.get_for_owner(&owner)?;
            if !prefs.calls_enabled {
                return Err(CommandError::Authorization("Calls disabled".into()));
            }
            let node = runtime.handle();
            if !prefs.assistance.enabled
                || prefs.voice_relay == crate::settings::VoiceRelay::Off
                || (prefs.voice_relay == crate::settings::VoiceRelay::Auto
                    && (!power_ok
                        || node.group_file_sharing_status().network_cost
                            != mesh_talk_core::node::NetworkCost::Unrestricted))
            {
                return Err(CommandError::Authorization(
                    "Call assistance disabled".into(),
                ));
            }
            let address = node.meeting_media_grant(group, grant, lock)?;
            Ok((address.ip().to_string(), address.port()))
        })
        .await
}

#[tauri::command]
pub async fn group_voice_media_retire(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    group: String,
    meeting: String,
    device: Option<String>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let group = parse_channel_id(&group)?;
    admission
        .with_runtime(|runtime| {
            runtime
                .handle()
                .retire_meeting_media(group, &meeting, device.as_deref());
            Ok(())
        })
        .await
}

/// Transform only exact-meeting negotiation at its originating or receiving device.
#[tauri::command]
pub async fn group_voice_envelope(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    settings: tauri::State<'_, crate::settings::SettingsState>,
    owner: String,
    request: GroupVoiceEnvelope,
) -> Result<String, CommandError> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let group = parse_channel_id(&request.group)?;
    admission
        .with_runtime(|runtime| {
            if !settings.get_for_owner(&owner)?.calls_enabled
                || request.peer.len() != 32
                || request.meeting.len() > 128
                || request.data.len() > 65536
            {
                return Err(CommandError::InvalidInput(
                    "Invalid meeting envelope".into(),
                ));
            }
            let node = runtime.handle();
            match request.direction {
                EnvelopeDirection::Seal => Ok(STANDARD.encode(node.seal_group_voice_signal(
                    group,
                    &request.meeting,
                    &request.peer,
                    request.data.as_bytes(),
                )?)),
                EnvelopeDirection::Open => {
                    let sealed = STANDARD.decode(request.data.as_bytes()).map_err(|_| {
                        CommandError::InvalidInput("Invalid meeting envelope".into())
                    })?;
                    String::from_utf8(node.open_group_voice_signal(
                        group,
                        &request.meeting,
                        &request.peer,
                        &sealed,
                    )?)
                    .map_err(|_| CommandError::InvalidInput("Invalid meeting negotiation".into()))
                }
            }
        })
        .await
}

#[derive(serde::Deserialize)]
pub struct GroupVoiceEnvelope {
    group: String,
    meeting: String,
    peer: String,
    direction: EnvelopeDirection,
    data: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum EnvelopeDirection {
    Seal,
    Open,
}

/// Read the exact group's current signed membership for a meeting device.
#[tauri::command]
pub async fn group_voice_member(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    settings: tauri::State<'_, crate::settings::SettingsState>,
    group_id: String,
    device_id: String,
) -> Result<Option<String>, CommandError> {
    let admission = RuntimeAdmission::capture_current(&app, &state)?;
    if group_id.len() != 64 || device_id.len() != 32 {
        return Ok(None);
    }
    let group = parse_channel_id(&group_id)?;
    admission
        .with_runtime(|runtime| {
            if !settings
                .get_for_owner(admission.lease().owner())?
                .calls_enabled
            {
                return Ok(None);
            }
            runtime
                .handle()
                .group_voice_member(group, &device_id)
                .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn history<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: tauri::State<'_, NodeState>,
    peer: String,
    limit: usize,
) -> Result<Vec<HistoryItem>, CommandError> {
    // Cap the page size so a frontend accident (e.g. a huge JS number) can't
    // request an unbounded scan; the node truncates to this anyway.
    let limit = limit.min(500);
    let guard = state.0.read().await;
    let rt = guard.as_ref().ok_or_else(CommandError::not_started)?;
    let public = rt
        .peer_public(&peer)
        .ok_or_else(|| CommandError::Validation(format!("unknown peer: {peer}")))?;
    let history = rt
        .history(&public, limit)?
        .into_iter()
        .map(HistoryItem::from)
        .collect();
    crate::app_lock::reject_if_locked(&app)?;
    Ok(history)
}

#[tauri::command]
pub async fn send_to_account(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    account: String,
    text: String,
    reply_to: Option<String>,
) -> Result<(), CommandError> {
    let result = async {
        let admission = RuntimeAdmission::capture_current(&app, &state)?;
        let reply = reply_to.as_deref().map(parse_event_id).transpose()?;
        admission
            .detached(move |runtime, admission| {
                Box::pin(async move {
                    let node = runtime.handle();
                    node.send_to_account_if(&account, text.as_bytes(), reply, |accept| {
                        admission.authorize_accept(runtime, accept)
                    })
                    .await
                    .map_err(CommandError::from)
                })
            })
            .await
    }
    .await;
    if result.is_err() {
        mesh_talk_core::transport::diagnostics::note_send_request_error();
    }
    result
}

/// Send an animated sticker as its own message. `convId` is the channel id (hex) when
/// `isChannel`, else the peer account id. `stickerId` is the bundled sticker's codepoint id;
/// `fallback` is the emoji char shown if the recipient lacks that sticker.
#[tauri::command]
pub async fn send_sticker(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    conv_id: String,
    sticker_id: String,
    fallback: String,
    is_channel: bool,
    expires_at_ms: Option<u64>,
) -> Result<(), CommandError> {
    let result = async {
        let admission = RuntimeAdmission::capture_current(&app, &state)?;
        let channel = is_channel.then(|| parse_channel_id(&conv_id)).transpose()?;
        admission
            .detached(move |runtime, admission| {
                Box::pin(async move {
                    let node = runtime.handle();
                    match channel {
                        Some(channel) => node
                            .send_sticker_channel_expiring_if(
                                channel,
                                &sticker_id,
                                fallback.as_bytes(),
                                expires_at_ms,
                                |commit| admission.authorize_accept(runtime, commit),
                            )
                            .await
                            .map_err(CommandError::from),
                        None => node
                            .send_sticker_to_account_expiring_if(
                                &conv_id,
                                &sticker_id,
                                fallback.as_bytes(),
                                expires_at_ms,
                                |accept| admission.authorize_accept(runtime, accept),
                            )
                            .await
                            .map_err(CommandError::from),
                    }
                })
            })
            .await
    }
    .await;
    if result.is_err() {
        mesh_talk_core::transport::diagnostics::note_send_request_error();
    }
    result
}

#[tauri::command]
pub async fn account_history<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: tauri::State<'_, NodeState>,
    account: String,
    limit: usize,
) -> Result<Vec<HistoryItem>, CommandError> {
    let limit = limit.min(500);
    let guard = state.0.read().await;
    let rt = guard.as_ref().ok_or_else(CommandError::not_started)?;
    let history = HistoryItem::account_history(&rt.handle(), &account, limit, None)?;
    crate::app_lock::reject_if_locked(&app)?;
    Ok(history)
}

#[tauri::command]
pub async fn react_dm(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    recipient: String,
    target: String,
    emoji: String,
    remove: bool,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&app, &state)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let id = parse_event_id(&target)?;
                let node = runtime.handle();
                node.react_dm_if(&recipient, id, &emoji, remove, |commit| {
                    admission.authorize_accept(runtime, commit)
                })
                .await
                .map_err(CommandError::from)
            })
        })
        .await
}

#[tauri::command]
pub async fn react_account(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    account: String,
    target: String,
    emoji: String,
    remove: bool,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&app, &state)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let id = parse_event_id(&target)?;
                let node = runtime.handle();
                node.react_to_account_if(&account, id, &emoji, remove, |commit| {
                    admission.authorize_accept(runtime, commit)
                })
                .await
                .map_err(CommandError::from)
            })
        })
        .await
}

/// Delete one message from THIS device only (local; not propagated). `conv_id` is the
/// channel id (hex) when `is_channel`, else the peer account id. `target` is the message id
/// the UI holds. The file rewrite runs on the blocking pool.
#[tauri::command]
pub async fn delete_message(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    conv_id: String,
    target: String,
    is_channel: bool,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&app, &state)?;

    let id = parse_event_id(&target)?;
    let channel = if is_channel {
        Some(parse_channel_id(&conv_id)?)
    } else {
        None
    };
    admission
        .blocking(move |runtime, _| {
            let node = runtime.handle();
            match channel {
                Some(channel) => node.delete_message(channel, id, false),
                None => node.delete_account_message(&conv_id, id),
            }
            .map(|_| ())
            .map_err(CommandError::from)
        })
        .await
}

/// Recall (unsend) one of OUR OWN messages within the 2-minute window — propagates to peers.
#[tauri::command]
pub async fn recall_message(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    conv_id: String,
    target: String,
    is_channel: bool,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&app, &state)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let id = parse_event_id(&target)?;
                let node = runtime.handle();
                if is_channel {
                    let channel = parse_channel_id(&conv_id)?;
                    node.recall_channel_if(channel, id, |commit| {
                        admission.authorize_accept(runtime, commit)
                    })
                    .await
                    .map_err(CommandError::from)
                } else {
                    node.recall_account_if(&conv_id, id, |commit| {
                        admission.authorize_accept(runtime, commit)
                    })
                    .await
                    .map_err(CommandError::from)
                }
            })
        })
        .await
}

/// Clear all locally-stored history for a conversation (text + files). Local only.
#[tauri::command]
pub async fn clear_conversation(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    conv_id: String,
    is_channel: bool,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&app, &state)?;

    let channel = if is_channel {
        Some(parse_channel_id(&conv_id)?)
    } else {
        None
    };
    admission
        .blocking(move |runtime, _| {
            let node = runtime.handle();
            match channel {
                Some(channel) => node.clear_conversation(channel),
                None => node.clear_account_conversation(&conv_id),
            }
            .map(|_| ())
            .map_err(CommandError::from)
        })
        .await
}

/// A search result hit for display in the UI.
#[derive(Serialize)]
pub struct SearchHitInfo {
    pub is_channel: bool,
    pub account_id: Option<String>,
    pub target: String,
    pub label: String,
    pub from_me: bool,
    pub who: String,
    pub text: String,
    pub wall_clock: u64,
}

#[tauri::command]
pub async fn search<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: tauri::State<'_, NodeState>,
    query: String,
) -> Result<Vec<SearchHitInfo>, CommandError> {
    let admission = RuntimeAdmission::capture_current(app.state::<AppState>().inner(), &state)?;
    let hits = admission
        .clone()
        .blocking(move |runtime, _| Ok(runtime.handle().search(&query)?))
        .await?;
    admission
        .with_runtime(move |_| {
            Ok(hits
                .into_iter()
                .map(|h| SearchHitInfo {
                    is_channel: h.is_channel,
                    account_id: h.account_id,
                    target: h.target,
                    label: h.label,
                    from_me: h.from_me,
                    who: h.who,
                    text: String::from_utf8_lossy(&h.text).into_owned(),
                    wall_clock: h.wall_clock,
                })
                .collect())
        })
        .await
}

#[cfg(test)]
mod call_ice_tests {
    use super::*;

    #[test]
    fn call_ice_config_scopes_dual_issuers_to_independent_replies() {
        let valid = |id| {
            Some(format!(
                r#"[{{"urls":["turn:{id}"],"username":"u","credential":"p"}},{{"urls":["stun:{id}"]}}]"#
            ))
        };
        let both = available_ice_servers([valid("a"), valid("b")]);
        assert_eq!(both.len(), 4);
        assert_eq!(both[2].urls, ["turn:b"]);
        for unavailable in [None, Some("invalid".into())] {
            assert_eq!(
                available_ice_servers([unavailable, valid("b")])[0].urls,
                ["turn:b"]
            );
        }
        assert!(available_ice_servers([None, None]).is_empty());
    }

    #[test]
    fn call_ice_config_scopes_explicit_local_consent() {
        let mut config = crate::settings::AppSettings {
            bridge_hub_id: "a".repeat(32),
            ..Default::default()
        };
        assert_eq!(preferred_call_office(&config), None);
        config.call_turn_office = "b".repeat(32);
        assert_eq!(
            preferred_call_office(&config),
            Some(("b".repeat(32), String::new()))
        );
        config.physical_lan_only = true;
        assert_eq!(preferred_call_office(&config), None);
        config.physical_lan_only = false;
        config.post_office_send_enabled = false;
        assert_eq!(preferred_call_office(&config), None);
    }

    #[test]
    fn call_ice_config_scopes_discovery_hint_to_an_explicit_office_pin() {
        let id = "abcdef0123456789abcdef0123456789";
        assert_eq!(parse_turn_office(id).unwrap(), (id, None));
        for addr in ["127.0.0.1:47478", "[::1]:47478"] {
            let setting = format!("{id}@{addr}");
            assert_eq!(
                parse_turn_office(&setting).unwrap(),
                (id, Some(addr.parse().unwrap()))
            );
        }
        for setting in [
            "127.0.0.1:47478".to_owned(),
            format!("{id}@host"),
            format!("{id}@127.0.0.1:0"),
            format!("{id}@224.0.0.1:47478"),
            id.to_uppercase(),
        ] {
            assert!(parse_turn_office(&setting).is_err());
        }
    }

    #[test]
    fn call_ice_config_scopes_credentials_and_rejects_bad_or_oversized_input() {
        let valid = r#"[{"urls":["stun:localhost:3478"]},{"urls":["turns:office:5349?transport=tcp"],"username":"device","credential":"ephemeral"}]"#;
        assert_eq!(parse_call_ice_servers(valid).unwrap().len(), 2);
        for invalid in [
            r#"[{"urls":["turn:office"]}]"#,
            r#"[{"urls":["https://office"]}]"#,
            r#"[{"urls":["turn:user@office"],"username":"a","credential":"b"}]"#,
            r#"[{"urls":[]}]"#,
            &" ".repeat(8193),
        ] {
            assert!(parse_call_ice_servers(invalid).is_err());
        }
        assert!(parse_call_ice_servers("[]").unwrap().is_empty());
    }
}
