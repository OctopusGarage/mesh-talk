//! Live encrypted group-audio endpoints. The control channel selects a pinned
//! office. Device-scoped tickets are delivered over authenticated group signals.
use super::{NodeState, parse_channel_id};
use crate::{commands::CommandError, runtime_admission::RuntimeAdmission, state::AppState};
use mesh_talk_core::node::{ConferenceGrants, ConferenceHost, ConferenceMode, ConferenceScope};
use serde::Serialize;
use tauri::Emitter;

fn configured_office() -> Option<String> {
    std::env::var("MESH_TALK_CALL_FANOUT_OFFICE")
        .ok()
        .or_else(|| std::env::var("MESH_TALK_CALL_TURN_OFFICE").ok())
        .and_then(|raw| {
            super::messaging::parse_turn_office(&raw)
                .ok()
                .map(|(id, _)| id.to_owned())
        })
}

#[derive(Serialize)]
pub struct RelayStatus {
    unrestricted: bool,
    power_ok: bool,
    forwarding: bool,
    congested: bool,
}

#[tauri::command]
pub async fn group_voice_fanout_status(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    group: String,
    meeting: String,
    automatic: bool,
) -> Result<RelayStatus, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let group = parse_channel_id(&group)?;
    let power_ok = !automatic
        || tokio::task::spawn_blocking(crate::network_cost::relay_power_ok)
            .await
            .unwrap_or(false);
    admission
        .with_runtime(|rt| {
            let node = rt.handle();
            if !node.conference_member_available(group) || meeting.is_empty() || meeting.len() > 128
            {
                return Err(CommandError::Authorization("Meeting unavailable".into()));
            }
            let (forwarding, congested) = node.conference_forwarding(group, &meeting);
            Ok(RelayStatus {
                unrestricted: node.group_file_sharing_status().network_cost
                    == mesh_talk_core::node::NetworkCost::Unrestricted,
                power_ok,
                forwarding,
                congested,
            })
        })
        .await
}

#[tauri::command]
pub async fn group_voice_fanout_candidates(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    group: String,
    meeting: String,
) -> Result<Vec<String>, CommandError> {
    if meeting.is_empty() || meeting.len() > 128 {
        return Ok(Vec::new());
    }
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let group = parse_channel_id(&group)?;
    let node = admission.with_runtime(|rt| Ok(rt.handle())).await?;
    let mut candidates = node
        .conference_offices(group, configured_office().as_deref())
        .await;
    admission
        .with_runtime(|rt| {
            if !std::sync::Arc::ptr_eq(&node, &rt.handle()) {
                return Err(CommandError::not_started());
            }
            if node.conference_member_available(group) {
                candidates.push(node.user_id())
            }
            Ok(candidates)
        })
        .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn group_voice_fanout_open(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    group: String,
    meeting: String,
    stream: String,
    host: String,
    subscribers: Vec<String>,
    publisher_device: Option<String>,
    upstream: Option<String>,
) -> Result<ConferenceGrants, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let group = parse_channel_id(&group)?;
    let lock = app.app_lock().subscribe_authorization()?;
    let node = admission.with_runtime(|rt| Ok(rt.handle())).await?;
    if publisher_device
        .as_ref()
        .is_some_and(|id| stream.split_once('.').is_none_or(|(p, _)| p != id))
    {
        return Err(CommandError::InvalidInput("Invalid track publisher".into()));
    }
    let host = if host == "office" {
        node.conference_offices(group, configured_office().as_deref())
            .await
            .into_iter()
            .next()
            .ok_or_else(|| CommandError::Authorization("Office unavailable".into()))?
    } else {
        host
    };
    node.open_conference(
        ConferenceScope {
            group,
            meeting,
            stream,
        },
        ConferenceHost {
            host,
            listeners: subscribers,
            upstream,
        },
        lock,
    )
    .await
    .map_err(Into::into)
}

#[derive(Clone, Serialize)]
struct Media<'a> {
    owner: &'a str,
    handle: &'a str,
    group: &'a str,
    meeting: &'a str,
    stream: &'a str,
    sequence: u64,
    bytes: &'a [u8],
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn group_voice_fanout_connect<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    group: String,
    meeting: String,
    stream: String,
    ticket: String,
    mode: ConferenceMode,
) -> Result<String, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let group_id = parse_channel_id(&group)?;
    let revision = app.app_lock().authorization_revision()?;
    let lock = app.app_lock().subscribe_authorization()?;
    let node = admission.with_runtime(|rt| Ok(rt.handle())).await?;
    let scope = ConferenceScope {
        group: group_id,
        meeting: meeting.clone(),
        stream: stream.clone(),
    };
    let source = std::sync::Arc::downgrade(&node);
    let state = state.inner().clone();
    node.connect_conference(scope, &ticket, mode, lock, move |id, sequence, bytes| {
        // A runtime transition drops this realtime frame without queueing it.
        let Ok(guard) = state.0.try_read() else {
            return;
        };
        let Some(runtime) = guard.as_ref() else {
            return;
        };
        if !source.ptr_eq(&std::sync::Arc::downgrade(&runtime.handle())) {
            return;
        }
        let _ = admission.checked_at_lock_revision(runtime, revision, || {
            handle
                .emit(
                    "group-voice-fanout-media",
                    Media {
                        owner: &owner,
                        handle: id,
                        group: &group,
                        meeting: &meeting,
                        stream: &stream,
                        sequence,
                        bytes,
                    },
                )
                .map_err(|e| CommandError::Internal(e.to_string()))
        });
    })
    .await
    .map_err(Into::into)
}

#[tauri::command]
pub async fn group_voice_fanout_send(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    handle: String,
    sequence: u64,
    bytes: Vec<u8>,
) -> Result<(), CommandError> {
    let revision = app.app_lock().authorization_revision()?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .with_runtime(|rt| {
            app.app_lock().with_unchanged_revision(revision, || {
                Ok(rt.handle().send_conference(&handle, sequence, &bytes)?)
            })
        })
        .await
}

#[tauri::command]
pub async fn group_voice_fanout_disconnect(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    handle: String,
) -> Result<(), CommandError> {
    RuntimeAdmission::capture(&app, &state, &owner)?
        .with_runtime(|rt| {
            rt.handle().disconnect_conference(&handle);
            Ok(())
        })
        .await
}

#[tauri::command]
pub async fn group_voice_fanout_close(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    group: String,
    meeting: String,
    stream: Option<String>,
) -> Result<(), CommandError> {
    let group = parse_channel_id(&group)?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .with_runtime(|rt| {
            rt.handle()
                .close_conference(group, &meeting, stream.as_deref());
            Ok(())
        })
        .await
}
