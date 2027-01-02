//! Owner-sensitive automatic delivery IPC. Legacy commands retain their shapes.

use crate::{
    chat_commands::{HistoryItem, NodeState},
    commands::CommandError,
    runtime_admission::RuntimeAdmission,
    state::AppState,
};
use mesh_talk_core::eventlog::EventId;
use serde::Serialize;

mod group_operations;
mod reactions;
mod search;
pub use group_operations::*;
pub use reactions::*;
pub use search::*;

fn parse_id(input: &str) -> Result<EventId, CommandError> {
    let bytes: [u8; 32] = hex::decode(input)
        .map_err(|_| CommandError::InvalidInput("malformed message id".into()))?
        .try_into()
        .map_err(|_| CommandError::InvalidInput("malformed message id".into()))?;
    Ok(EventId::new(bytes))
}

fn validate_account(account: &str) -> Result<(), CommandError> {
    if account.len() != 32 || hex::decode(account).is_err() {
        return Err(CommandError::InvalidInput("malformed account id".into()));
    }
    Ok(())
}

#[derive(Serialize)]
pub struct NodeIdentity {
    owner: String,
    display_name: String,
    device_id: String,
    account_id: String,
    history_revision: u64,
    supports_push_state: bool,
    supports_bounded_delivery: bool,
    runtime_id: Option<String>,
}

/// Atomically observes Session + runtime identity, including installation authority.
#[tauri::command]
pub async fn owner_node_identity(
    owner: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<NodeIdentity, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    admission
        .with_runtime(|runtime| {
            Ok(NodeIdentity {
                owner,
                device_id: runtime.user_id().into(),
                account_id: runtime.account_id().into(),
                display_name: runtime.display_name(),
                history_revision: runtime.account_history_revision(),
                supports_push_state: true,
                supports_bounded_delivery: runtime.handle().bounded_delivery(),
                runtime_id: node.installed_runtime_id(admission.lease())?,
            })
        })
        .await
}

#[derive(Serialize)]
pub struct RosterObservation {
    identity: NodeIdentity,
    peers: Vec<crate::chat_commands::PeerInfo>,
    people: std::collections::HashMap<String, crate::chat_commands::PresenceInfo>,
}

/// One authorized discovery read; group metadata and bodies have separate owners.
#[tauri::command]
pub async fn owner_roster_observation(
    owner: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<RosterObservation, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    roster_observation_with_snapshot(&admission, &node, owner, |handle| async move {
        handle.cached_peer_snapshot_async().await
    })
    .await
}

async fn roster_observation_with_snapshot<F, Fut>(
    admission: &RuntimeAdmission,
    node: &NodeState,
    owner: String,
    snapshot: F,
) -> Result<RosterObservation, CommandError>
where
    F: FnOnce(std::sync::Arc<mesh_talk_core::node::Node>) -> Fut,
    Fut: std::future::Future<
            Output = std::io::Result<Vec<mesh_talk_core::discovery::roster::PeerRecord>>,
        >,
{
    let handle = admission
        .with_runtime(|runtime| {
            if !runtime.discovery_available() {
                return Err(CommandError::Internal("discovery unavailable".into()));
            }
            Ok(runtime.handle())
        })
        .await?;
    let peers = snapshot(handle.clone()).await;
    admission
        .with_runtime(|runtime| {
            if !runtime.discovery_available() || !std::sync::Arc::ptr_eq(&runtime.handle(), &handle)
            {
                return Err(CommandError::not_started());
            }
            let peers = peers.map_err(|error| CommandError::Io(error.to_string()))?;
            let people = crate::chat_commands::project_people(runtime, &peers);
            Ok(RosterObservation {
                identity: NodeIdentity {
                    owner,
                    device_id: runtime.user_id().into(),
                    account_id: runtime.account_id().into(),
                    display_name: runtime.display_name(),
                    history_revision: runtime.account_history_revision(),
                    supports_push_state: true,
                    supports_bounded_delivery: runtime.handle().bounded_delivery(),
                    runtime_id: node.installed_runtime_id(admission.lease())?,
                },
                peers: peers
                    .into_iter()
                    .map(|peer| crate::chat_commands::PeerInfo::for_node(&handle, peer))
                    .collect(),
                people,
            })
        })
        .await
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum ConditionalPresence {
    Unchanged { unchanged: bool },
    Full(crate::chat_commands::PresenceResponse),
}

#[tauri::command]
pub async fn owner_presence_if_groups_changed(
    owner: String,
    known_group_revision: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<ConditionalPresence, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    presence_if_groups_changed(&admission, &known_group_revision, || {
        crate::chat_commands::get_presence_for_state(&node, Some(String::new()))
    })
    .await
}

async fn presence_if_groups_changed<F, Fut>(
    admission: &RuntimeAdmission,
    known_group_revision: &str,
    refresh: F,
) -> Result<ConditionalPresence, CommandError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<crate::chat_commands::PresenceResponse, CommandError>>,
{
    presence_if_groups_changed_with_revision(
        admission,
        known_group_revision,
        |node, work| group_revision_with_work(node, work, |node| node.group_projection_revision()),
        refresh,
    )
    .await
}

async fn group_revision_with_work(
    node: std::sync::Arc<mesh_talk_core::node::Node>,
    work: mesh_talk_core::node::ParticipantWork,
    read: impl FnOnce(
        std::sync::Arc<mesh_talk_core::node::Node>,
    ) -> Result<[u8; 32], mesh_talk_core::eventlog::LogError>
    + Send
    + 'static,
) -> Result<String, CommandError> {
    let mut tasks = tokio::task::JoinSet::new();
    if !work.spawn(&mut tasks, move || read(node)) {
        return Err(CommandError::not_started());
    }
    tasks
        .join_next()
        .await
        .ok_or_else(CommandError::not_started)?
        .map_err(|error| CommandError::Internal(error.to_string()))?
        .map(hex::encode)
        .map_err(|error| CommandError::Io(error.to_string()))
}

async fn presence_if_groups_changed_with_revision<F, Fut, R, Revision>(
    admission: &RuntimeAdmission,
    known_group_revision: &str,
    revision: R,
    refresh: F,
) -> Result<ConditionalPresence, CommandError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<crate::chat_commands::PresenceResponse, CommandError>>,
    R: FnOnce(
        std::sync::Arc<mesh_talk_core::node::Node>,
        mesh_talk_core::node::ParticipantWork,
    ) -> Revision,
    Revision: std::future::Future<Output = Result<String, CommandError>>,
{
    crate::chat_commands::validate_group_revision(Some(known_group_revision))?;
    let (handle, work) = admission
        .with_runtime(|runtime| {
            if !runtime.discovery_available() {
                return Err(CommandError::Internal("discovery unavailable".into()));
            }
            Ok((runtime.handle(), runtime.blocking_work()))
        })
        .await?;
    let observed_revision = revision(handle.clone(), work).await;
    let observed_revision = admission
        .with_runtime(|runtime| {
            if !runtime.discovery_available() || !std::sync::Arc::ptr_eq(&runtime.handle(), &handle)
            {
                return Err(CommandError::not_started());
            }
            observed_revision
        })
        .await?;
    let unchanged = !known_group_revision.is_empty() && known_group_revision == observed_revision;
    if unchanged {
        return Ok(ConditionalPresence::Unchanged { unchanged: true });
    }
    let response = refresh().await;
    admission
        .with_runtime(|runtime| {
            if !runtime.discovery_available() || !std::sync::Arc::ptr_eq(&runtime.handle(), &handle)
            {
                return Err(CommandError::not_started());
            }
            response.map(ConditionalPresence::Full)
        })
        .await
}

/// Observe authenticated startup identity without admitting node operations.
#[tauri::command]
pub fn owner_startup_identity(
    owner: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Option<crate::chat_commands::StartupIdentity>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    node.startup_identity(app.session(), admission.lease(), app.app_lock())
}

#[tauri::command]
pub async fn owner_enqueue_text(
    owner: String,
    account: String,
    text: String,
    reply_to: Option<String>,
    expires_at_ms: Option<u64>,
    protection: Option<mesh_talk_core::node::MessageProtection>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<String, CommandError> {
    let started = std::time::Instant::now();
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    validate_account(&account)?;
    let reply = reply_to.as_deref().map(parse_id).transpose()?;
    let result = admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let handle = runtime.handle();
                let id = if let Some(protection) = protection {
                    handle
                        .enqueue_protected_to_account_expiring_if(
                            &account,
                            text.as_bytes(),
                            reply,
                            expires_at_ms,
                            protection,
                            |accept| admission.authorize_accept(runtime, accept),
                        )
                        .await
                } else {
                    handle
                        .enqueue_to_account_expiring_if(
                            &account,
                            text.as_bytes(),
                            reply,
                            expires_at_ms,
                            |accept| admission.authorize_accept(runtime, accept),
                        )
                        .await
                }
                .map_err(CommandError::from)?;
                Ok(hex::encode(id.as_bytes()))
            })
        })
        .await;
    if started.elapsed() >= std::time::Duration::from_secs(1) {
        log::warn!(
            target: "mesh_talk::delivery",
            "slow local text acceptance elapsed_ms={} outcome={}",
            started.elapsed().as_millis(),
            if result.is_ok() { "accepted" } else { "rejected" },
        );
    }
    result
}

#[tauri::command]
pub async fn owner_enqueue_sticker(
    owner: String,
    account: String,
    sticker_id: String,
    fallback: String,
    expires_at_ms: Option<u64>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<String, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    validate_account(&account)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let id = runtime
                    .handle()
                    .enqueue_sticker_to_account_expiring_if(
                        &account,
                        &sticker_id,
                        fallback.as_bytes(),
                        expires_at_ms,
                        |accept| admission.authorize_accept(runtime, accept),
                    )
                    .await
                    .map_err(CommandError::from)?;
                Ok(hex::encode(id.as_bytes()))
            })
        })
        .await
}

/// Network fanout retains admission, but cannot hold the acceptance IPC open.
fn flush_channel_acceptance(
    admission: RuntimeAdmission,
    channel: mesh_talk_core::eventlog::ConversationId,
    id: EventId,
    file: Option<mesh_talk_core::eventlog::ConversationId>,
) {
    tauri::async_runtime::spawn(async move {
        let _ = admission
            .detached(move |runtime, _| {
                Box::pin(async move {
                    let node = runtime.handle();
                    if let Some(file) = file {
                        node.flush_channel_file_record(channel, file, id).await;
                    } else {
                        node.flush_accepted_message(
                            &mesh_talk_core::node::MessageDestination::Channel(channel),
                            id,
                        )
                        .await;
                    }
                    Ok(())
                })
            })
            .await;
    });
}

#[tauri::command]
pub async fn owner_enqueue_channel_text(
    owner: String,
    channel_id: String,
    text: String,
    reply_to: Option<String>,
    expires_at_ms: Option<u64>,
    protection: Option<mesh_talk_core::node::MessageProtection>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<String, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let channel = crate::chat_commands::parse_channel_id(&channel_id)?;
    let reply = reply_to.as_deref().map(parse_id).transpose()?;
    let flush = admission.clone();
    let id = admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let handle = runtime.handle();
                if let Some(protection) = protection {
                    handle.enqueue_protected_channel_message_reply_expiring_if(
                        channel,
                        text.as_bytes(),
                        reply,
                        expires_at_ms,
                        protection,
                        |accept| admission.authorize_accept(runtime, accept),
                    )
                } else {
                    handle.enqueue_channel_message_reply_expiring_if(
                        channel,
                        text.as_bytes(),
                        reply,
                        expires_at_ms,
                        |accept| admission.authorize_accept(runtime, accept),
                    )
                }
                .map_err(CommandError::from)
            })
        })
        .await?;
    flush_channel_acceptance(flush, channel, id, None);
    Ok(id.to_hex())
}

#[tauri::command]
pub async fn owner_enqueue_channel_sticker(
    owner: String,
    channel_id: String,
    sticker_id: String,
    fallback: String,
    expires_at_ms: Option<u64>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<String, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let channel = crate::chat_commands::parse_channel_id(&channel_id)?;
    let flush = admission.clone();
    let id = admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                runtime
                    .handle()
                    .enqueue_sticker_channel_expiring_if(
                        channel,
                        &sticker_id,
                        fallback.as_bytes(),
                        expires_at_ms,
                        |accept| admission.authorize_accept(runtime, accept),
                    )
                    .map_err(CommandError::from)
            })
        })
        .await?;
    flush_channel_acceptance(flush, channel, id, None);
    Ok(id.to_hex())
}

#[tauri::command]
pub async fn owner_enqueue_channel_file<R: tauri::Runtime>(
    owner: String,
    channel_id: String,
    path: String,
    media: bool,
    progress_key: Option<String>,
    expires_at_ms: Option<u64>,
    protection: Option<mesh_talk_core::node::MessageProtection>,
    handle: tauri::AppHandle<R>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<AcceptedFile, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let channel = crate::chat_commands::parse_channel_id(&channel_id)?;
    let flush = admission.clone();
    let cleanup = handle.clone();
    let mut progress =
        crate::events::ProgressThrottle::new(handle, progress_key.unwrap_or(channel_id), "prepare");
    let (id, file) = admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let kind = if media {
                    mesh_talk_core::file::FileKind::Media
                } else {
                    mesh_talk_core::file::FileKind::File
                };
                let handle = runtime.handle();
                let on_progress =
                    move |p: mesh_talk_core::node::FileProgress| progress.emit(p.done, p.total);
                let result = if let Some(protection) = protection {
                    handle
                        .enqueue_protected_file_channel_progress_expiring_if(
                            channel,
                            std::path::Path::new(&path),
                            kind,
                            on_progress,
                            expires_at_ms,
                            protection,
                            |accept| admission.authorize_accept(runtime, accept),
                        )
                        .await
                } else {
                    handle
                        .enqueue_file_channel_progress_expiring_if(
                            channel,
                            std::path::Path::new(&path),
                            kind,
                            on_progress,
                            expires_at_ms,
                            |accept| admission.authorize_accept(runtime, accept),
                        )
                        .await
                };
                let accepted = result.map_err(CommandError::from)?;
                crate::chat_commands::cleanup_pasted_file(&cleanup, &path);
                Ok(accepted)
            })
        })
        .await?;
    flush_channel_acceptance(flush, channel, id, Some(file));
    Ok(AcceptedFile {
        id: id.to_hex(),
        file_conv: hex::encode(file.as_bytes()),
    })
}

#[derive(Serialize)]
pub struct AcceptedFile {
    id: String,
    #[serde(rename = "fileConv")]
    file_conv: String,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AttachmentTransferMode {
    Encrypted,
    PlainTcp,
}

impl From<AttachmentTransferMode> for mesh_talk_core::file::TransferMode {
    fn from(mode: AttachmentTransferMode) -> Self {
        match mode {
            AttachmentTransferMode::Encrypted => Self::Encrypted,
            AttachmentTransferMode::PlainTcp => Self::PlainTcp,
        }
    }
}

#[tauri::command]
pub async fn owner_enqueue_file<R: tauri::Runtime>(
    owner: String,
    account: String,
    path: String,
    media: bool,
    progress_key: Option<String>,
    expires_at_ms: Option<u64>,
    protection: Option<mesh_talk_core::node::MessageProtection>,
    transfer_mode: Option<AttachmentTransferMode>,
    handle: tauri::AppHandle<R>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<AcceptedFile, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    validate_account(&account)?;
    let plaintext = transfer_mode == Some(AttachmentTransferMode::PlainTcp);
    if plaintext && protection.is_some() {
        return Err(CommandError::InvalidInput(
            "protected attachments use encrypted transfer".into(),
        ));
    }
    let cleanup_handle = handle.clone();
    let mut progress = crate::events::ProgressThrottle::new(
        handle,
        progress_key.unwrap_or_else(|| account.clone()),
        "prepare",
    );
    #[cfg(test)]
    let progress_hook = app.owner_file_progress_hook.clone();
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let kind = if media {
                    mesh_talk_core::file::FileKind::Media
                } else {
                    mesh_talk_core::file::FileKind::File
                };
                let handle = runtime.handle();
                let on_progress = move |p: mesh_talk_core::node::FileProgress| {
                    progress.emit(p.done, p.total);
                    #[cfg(test)]
                    {
                        let hook = progress_hook.lock().unwrap().take();
                        if let Some(hook) = hook {
                            hook();
                        }
                    }
                };
                let result = if let Some(protection) = protection {
                    handle
                        .enqueue_protected_file_to_account_progress_expiring_if(
                            &account,
                            std::path::Path::new(&path),
                            kind,
                            on_progress,
                            expires_at_ms,
                            protection,
                            |accept| admission.authorize_accept(runtime, accept),
                        )
                        .await
                } else if plaintext {
                    handle
                        .enqueue_plain_file_to_account_progress_expiring_if(
                            &account,
                            std::path::Path::new(&path),
                            kind,
                            on_progress,
                            expires_at_ms,
                            |accept| admission.authorize_accept(runtime, accept),
                        )
                        .await
                } else {
                    handle
                        .enqueue_file_to_account_progress_expiring_if(
                            &account,
                            std::path::Path::new(&path),
                            kind,
                            on_progress,
                            expires_at_ms,
                            |accept| admission.authorize_accept(runtime, accept),
                        )
                        .await
                };
                let (id, conv) = result.map_err(CommandError::from)?;
                crate::chat_commands::cleanup_pasted_file(&cleanup_handle, &path);
                Ok(AcceptedFile {
                    id: hex::encode(id.as_bytes()),
                    file_conv: hex::encode(conv.as_bytes()),
                })
            })
        })
        .await
}

#[tauri::command]
pub async fn owner_request_dm_repair<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    owner: String,
    account: String,
    device: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<(), CommandError> {
    crate::app_lock::reject_if_locked(&handle)?;
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    validate_account(&account)?;
    if device.len() != 32 || hex::decode(&device).is_err() {
        return Err(CommandError::InvalidInput("malformed device id".into()));
    }
    admission
        .blocking(move |runtime, _| {
            runtime.handle().request_dm_repair(&account, &device);
            Ok(())
        })
        .await
}

#[tauri::command]
pub async fn owner_account_history<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    owner: String,
    account: String,
    limit: usize,
    since_ms: Option<u64>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Vec<HistoryItem>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    validate_account(&account)?;
    let history = admission
        .blocking(move |runtime, _| {
            HistoryItem::account_history(&runtime.handle(), &account, limit, since_ms)
        })
        .await?;
    crate::app_lock::reject_if_locked(&handle)?;
    Ok(history)
}

#[derive(Serialize)]
pub struct MessageStatus {
    id: String,
    status: mesh_talk_core::node::DeliveryStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    custody_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timing: Option<mesh_talk_core::node::DeliveryTiming>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    other_confirmations: Vec<mesh_talk_core::node::DeliveryTiming>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observation: Option<mesh_talk_core::node::DeliveryObservation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    custody: Option<mesh_talk_core::node::DeliveryCustody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_progress: Option<OutgoingFileStatus>,
}

#[derive(Serialize)]
pub struct OutgoingFileStatus {
    done: u32,
    total: u32,
    delivered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    consent: Option<&'static str>,
}

#[tauri::command]
pub async fn owner_delivery_statuses(
    owner: String,
    account: String,
    ids: Vec<String>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Vec<MessageStatus>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    validate_account(&account)?;
    if ids.len() > 256 {
        return Err(CommandError::InvalidInput(
            "at most 256 message ids are allowed".into(),
        ));
    }
    let ids = ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<Result<Vec<_>, _>>()?;
    admission
        .with_runtime(|runtime| {
            let timings = runtime.handle().account_delivery_timings(&account, &ids);
            let custody = runtime
                .handle()
                .account_delivery_custody_details(&account, &ids);
            Ok(runtime
                .handle()
                .account_delivery_observations(&account, &ids)
                .into_iter()
                .map(|(id, status, observation)| MessageStatus {
                    id: hex::encode(id.as_bytes()),
                    status,
                    custody_at: custody.get(&id).map(|(_, at)| *at),
                    timing: timings.get(&id).and_then(|rows| rows.first().copied()),
                    other_confirmations: timings
                        .get(&id)
                        .map(|rows| rows.iter().skip(1).copied().collect())
                        .unwrap_or_default(),
                    observation,
                    custody: (status == mesh_talk_core::node::DeliveryStatus::Awaiting)
                        .then(|| custody.get(&id).map(|(kind, _)| *kind))
                        .flatten(),
                    file_progress: runtime.handle().outgoing_file_progress(id).map(|progress| {
                        OutgoingFileStatus {
                            done: progress.done,
                            total: progress.total,
                            delivered: progress.delivered,
                            consent: if progress.mixed_devices {
                                Some("mixed")
                            } else {
                                progress.consent.map(|decision| match decision {
                                    mesh_talk_core::node::ReceiveDecision::Pending => "pending",
                                    mesh_talk_core::node::ReceiveDecision::Declined => "declined",
                                    mesh_talk_core::node::ReceiveDecision::Accepted => "accepted",
                                })
                            },
                        }
                    }),
                })
                .collect())
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::CommandError;
    use crate::{
        chat_commands::NodeState,
        services::{auth_service::AuthService, user::User},
        state::AppState,
    };
    use mesh_talk_core::{identity::manager::IdentityManager, storage::file_manager::FileManager};
    use std::sync::Arc;

    fn user(owner: &str) -> User {
        User {
            user_id: owner.into(),
            account_login_name: None,
            name: owner.into(),
            display_name: owner.into(),
            address: "fixture".into(),
            created_at: 0,
            last_seen: 0,
            is_online: true,
        }
    }

    fn reserve_discovery_port() -> tokio::net::UdpSocket {
        // Match runtime discovery's reuse options and wildcard address, retaining
        // ownership through startup rather than returning an unreserved port.
        tauri::async_runtime::block_on(async {
            mesh_talk_core::transport::net::discovery_socket(0).unwrap()
        })
    }

    fn held_roster_owner_control(groups: bool) {
        let fixture = Fixture::new();
        let replacement_root = tempfile::tempdir().unwrap();
        tauri::async_runtime::block_on(async {
            let replacement = mesh_talk_core::node::NodeRuntime::start(
                replacement_root.path(),
                "alice",
                "Replacement",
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
            let admission =
                super::RuntimeAdmission::capture(&fixture.app_state, &fixture.node, "alice")
                    .unwrap();
            let state = fixture.node.clone();
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = tokio::sync::oneshot::channel();
            let query = tokio::spawn(async move {
                if groups {
                    super::presence_if_groups_changed(&admission, "", || async {
                        let response = crate::chat_commands::get_presence_for_state(
                            &state,
                            Some(String::new()),
                        )
                        .await?;
                        entered_tx.send(()).unwrap();
                        release_rx.await.unwrap();
                        Ok(response)
                    })
                    .await
                    .map(|_| ())
                } else {
                    super::roster_observation_with_snapshot(
                        &admission,
                        &state,
                        "alice".into(),
                        |node| async move {
                            entered_tx.send(()).unwrap();
                            release_rx.await.unwrap();
                            node.cached_peer_snapshot_async().await
                        },
                    )
                    .await
                    .map(|_| ())
                }
            });
            tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
                .await
                .unwrap()
                .unwrap();
            let access =
                tokio::time::timeout(std::time::Duration::from_secs(2), fixture.node.0.write())
                    .await;
            let available = access.is_ok();
            let old = if let Ok(mut guard) = access {
                guard.replace(replacement)
            } else {
                replacement.stop().await;
                None
            };
            release_tx.send(()).unwrap();
            let result = tokio::time::timeout(std::time::Duration::from_secs(5), query)
                .await
                .unwrap()
                .unwrap();
            if let Some(old) = old {
                old.stop().await;
            }
            assert!(
                available,
                "snapshot/group observation cannot retain the runtime slot"
            );
            assert!(
                result.is_err(),
                "same owner replacement must fence the old completion"
            );
        });
    }

    #[test]
    fn roster_snapshot_fences_same_owner_runtime_replacement_without_holding_slot() {
        held_roster_owner_control(false);
    }

    #[test]
    fn roster_group_response_fences_same_owner_runtime_replacement_without_holding_slot() {
        held_roster_owner_control(true);
    }

    #[test]
    fn roster_held_group_metadata_keeps_registered_identity_and_peer_observation_available() {
        let fixture = Fixture::new();
        let admission =
            super::RuntimeAdmission::capture(&fixture.app_state, &fixture.node, "alice").unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let revision = tauri::async_runtime::block_on(admission.with_runtime(|runtime| {
            Ok(hex::encode(
                runtime.handle().group_projection_revision().unwrap(),
            ))
        }))
        .unwrap();
        let query = tauri::async_runtime::spawn(async move {
            super::presence_if_groups_changed_with_revision(
                &admission,
                &revision,
                |node, work| {
                    super::group_revision_with_work(node, work, move |node| {
                        entered_tx.send(()).unwrap();
                        release_rx
                            .recv_timeout(std::time::Duration::from_secs(10))
                            .unwrap();
                        node.group_projection_revision()
                    })
                },
                || async { unreachable!("equal group metadata cannot start body work") },
            )
            .await
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let webview = fixture.webview.clone();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let observer = std::thread::spawn(move || {
            let identity = invoke(
                &webview,
                "owner_node_identity",
                serde_json::json!({"owner":"alice"}),
            );
            let roster = invoke(
                &webview,
                "owner_roster_observation",
                serde_json::json!({"owner":"alice"}),
            );
            finished_tx.send((identity, roster)).unwrap();
        });
        let observed = finished_rx.recv_timeout(std::time::Duration::from_secs(5));
        release_tx.send(()).unwrap();
        let completed = tauri::async_runtime::block_on(query).unwrap().unwrap();
        observer.join().unwrap();
        assert!(matches!(
            completed,
            super::ConditionalPresence::Unchanged { unchanged: true }
        ));
        let (identity, roster) =
            observed.expect("held group metadata must not retain session or runtime-slot guards");
        assert!(identity.is_ok() && roster.is_ok());
    }

    #[test]
    fn roster_cancelled_metadata_observer_retains_actual_work_in_runtime_retirement() {
        let fixture = Fixture::new();
        tauri::async_runtime::block_on(async {
            let admission =
                super::RuntimeAdmission::capture(&fixture.app_state, &fixture.node, "alice")
                    .unwrap();
            let (node, work) = admission
                .with_runtime(|runtime| Ok((runtime.handle(), runtime.blocking_work())))
                .await
                .unwrap();
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let observer = tokio::spawn(super::group_revision_with_work(node, work, move |node| {
                entered_tx.send(()).unwrap();
                release_rx
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .unwrap();
                node.group_projection_revision()
            }));
            tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
                .await
                .unwrap()
                .unwrap();
            observer.abort();
            assert!(observer.await.is_err());
            let runtime = fixture.node.0.write().await.take().unwrap();
            let mut retirement = tokio::spawn(runtime.stop());
            let retained =
                tokio::time::timeout(std::time::Duration::from_millis(50), &mut retirement)
                    .await
                    .is_err();
            release_tx.send(()).unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5), retirement)
                .await
                .unwrap()
                .unwrap();
            assert!(
                retained,
                "cancelled observer cannot release the actual blocking worker retirement permit"
            );
        });
    }

    #[test]
    fn roster_failed_observations_recheck_authority_before_publishing_source_errors() {
        for boundary in 0..3 {
            let fixture = Fixture::new();
            tauri::async_runtime::block_on(async {
                let admission =
                    super::RuntimeAdmission::capture(&fixture.app_state, &fixture.node, "alice")
                        .unwrap();
                let replace = || {
                    fixture.app_state.session().set(
                        "replacement".into(),
                        user("alice"),
                        "pw".into(),
                    )
                };
                let result = match boundary {
                    0 => super::roster_observation_with_snapshot(
                        &admission,
                        &fixture.node,
                        "alice".into(),
                        |_| async {
                            replace();
                            Err(std::io::Error::other("retired source cache error"))
                        },
                    )
                    .await
                    .map(|_| ()),
                    1 => super::presence_if_groups_changed_with_revision(
                        &admission,
                        "",
                        |_, _| async {
                            replace();
                            Err(CommandError::Io("retired source metadata error".into()))
                        },
                        || async { unreachable!() },
                    )
                    .await
                    .map(|_| ()),
                    _ => super::presence_if_groups_changed(&admission, "", || async {
                        replace();
                        Err(CommandError::Io("retired source group error".into()))
                    })
                    .await
                    .map(|_| ()),
                };
                assert!(
                    matches!(result, Err(CommandError::Authorization(_))),
                    "boundary {boundary}: retired source errors must not become current owner failures"
                );
            });
        }
    }

    #[test]
    fn roster_owner_rejects_same_owner_session_generation_replacement() {
        let fixture = Fixture::new();
        tauri::async_runtime::block_on(async {
            let admission =
                super::RuntimeAdmission::capture(&fixture.app_state, &fixture.node, "alice")
                    .unwrap();
            let app = fixture.app_state.clone();
            let response = super::roster_observation_with_snapshot(
                &admission,
                &fixture.node,
                "alice".into(),
                |node| async move {
                    app.session()
                        .set("replacement".into(), user("alice"), "pw".into());
                    node.cached_peer_snapshot_async().await
                },
            )
            .await;
            assert!(matches!(response, Err(CommandError::Authorization(_))));
        });
    }

    #[test]
    fn roster_group_body_failure_is_explicit_and_equal_metadata_never_starts_it() {
        let fixture = Fixture::new();
        tauri::async_runtime::block_on(async {
            let admission =
                super::RuntimeAdmission::capture(&fixture.app_state, &fixture.node, "alice")
                    .unwrap();
            let revision = admission
                .with_runtime(|runtime| {
                    Ok(hex::encode(
                        runtime.handle().group_projection_revision().unwrap(),
                    ))
                })
                .await
                .unwrap();
            let failed = || async {
                Err(CommandError::Io(
                    "controlled full group body failure".into(),
                ))
            };
            let unchanged = super::presence_if_groups_changed(&admission, &revision, failed)
                .await
                .unwrap();
            assert!(matches!(
                unchanged,
                super::ConditionalPresence::Unchanged { unchanged: true }
            ));
            let error = super::presence_if_groups_changed(&admission, "", failed).await;
            assert!(matches!(error, Err(CommandError::Io(_))));
        });
    }

    #[test]
    fn roster_owner_reads_once_and_equal_groups_skip_the_entire_full_pipeline() {
        let fixture = Fixture::new();
        tauri::async_runtime::block_on(async {
            let admission =
                super::RuntimeAdmission::capture(&fixture.app_state, &fixture.node, "alice")
                    .unwrap();
            let reads = std::sync::atomic::AtomicUsize::new(0);
            let observed = super::roster_observation_with_snapshot(
                &admission,
                &fixture.node,
                "alice".into(),
                |node| {
                    let reads = &reads;
                    async move {
                        reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        node.cached_peer_snapshot_async().await
                    }
                },
            )
            .await
            .unwrap();
            assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert!(!observed.people.is_empty());
            let revision = admission
                .with_runtime(|runtime| {
                    Ok(hex::encode(
                        runtime.handle().group_projection_revision().unwrap(),
                    ))
                })
                .await
                .unwrap();
            let body_reads = std::sync::atomic::AtomicUsize::new(0);
            let response = super::presence_if_groups_changed(&admission, &revision, || async {
                body_reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                crate::chat_commands::get_presence_for_state(&fixture.node, Some(String::new()))
                    .await
            })
            .await
            .unwrap();
            assert!(matches!(
                response,
                super::ConditionalPresence::Unchanged { unchanged: true }
            ));
            assert_eq!(body_reads.load(std::sync::atomic::Ordering::SeqCst), 0);
            for known in [String::new(), "f".repeat(64)] {
                let response = super::presence_if_groups_changed(&admission, &known, || async {
                    body_reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    crate::chat_commands::get_presence_for_state(&fixture.node, Some(String::new()))
                        .await
                })
                .await
                .unwrap();
                assert!(matches!(response, super::ConditionalPresence::Full(_)));
            }
            assert_eq!(body_reads.load(std::sync::atomic::Ordering::SeqCst), 2);
        });
    }

    #[test]
    fn registered_roster_preserves_real_snapshot_io_failure_and_recovers() {
        let fixture = Fixture::new();
        let cache = fixture.root.path().join("accounts/alice/peer-proofs");
        let bytes = std::fs::read(&cache).unwrap();
        std::fs::remove_file(&cache).unwrap();
        std::fs::create_dir(&cache).unwrap();
        fixture.offline_peer();
        let failed = fixture.invoke(
            "owner_roster_observation",
            serde_json::json!({"owner":"alice"}),
        );
        std::fs::remove_dir(&cache).unwrap();
        std::fs::write(&cache, bytes).unwrap();
        assert_eq!(
            failed.unwrap_err()["kind"],
            "io",
            "real cache persistence failure must remain an IO error"
        );
        let response = fixture
            .invoke(
                "owner_roster_observation",
                serde_json::json!({"owner":"alice"}),
            )
            .unwrap();
        assert!(!response["peers"].as_array().unwrap().is_empty());
    }

    #[test]
    fn registered_conditional_presence_returns_unchanged_only_for_applied_revision() {
        let fixture = Fixture::new();
        let full = fixture
            .invoke(
                "owner_presence_if_groups_changed",
                serde_json::json!({"owner":"alice", "knownGroupRevision":""}),
            )
            .unwrap();
        assert!(full["groups"].is_object());
        let unchanged = fixture
            .invoke(
                "owner_presence_if_groups_changed",
                serde_json::json!({"owner":"alice", "knownGroupRevision":full["groups_revision"]}),
            )
            .unwrap();
        assert_eq!(unchanged, serde_json::json!({"unchanged":true}));
    }

    #[test]
    fn registered_roster_observation_is_owner_scoped_and_people_only() {
        let fixture = Fixture::new();
        let response = fixture
            .invoke(
                "owner_roster_observation",
                serde_json::json!({"owner":"alice"}),
            )
            .unwrap();
        assert!(response["peers"].is_array());
        assert!(response["people"].is_object());
        assert_eq!(response["identity"]["owner"], "alice");
        assert!(response.get("groups").is_none());
        assert!(
            fixture
                .invoke(
                    "owner_roster_observation",
                    serde_json::json!({"owner":"bob"})
                )
                .is_err()
        );
    }

    #[test]
    fn discovery_reservation_survives_competing_nonreuse_bind_until_runtime_start() {
        let root = tempfile::tempdir().unwrap();
        let reservation = reserve_discovery_port();
        let port = reservation.local_addr().unwrap().port();
        let competitor = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, port));
        let competitor_blocked = competitor.is_err();
        let started = tauri::async_runtime::block_on(mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            "reserved",
            "Reserved",
            "pw",
            port,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        ));
        drop(reservation);
        drop(competitor);
        let startup_error = started.as_ref().err().map(ToString::to_string);
        if let Ok(runtime) = started {
            tauri::async_runtime::block_on(runtime.stop());
        }
        assert!(
            competitor_blocked,
            "non-reuse competitor acquired reserved port; real startup error: {startup_error:?}"
        );
        assert!(
            startup_error.is_none(),
            "compatible reservation prevented runtime startup: {startup_error:?}"
        );
    }

    #[test]
    fn registered_moments_are_private_and_owner_scoped() {
        use serde_json::json;
        let fixture = Fixture::new();
        let read = |open| {
            fixture
                .invoke(
                    "moment_feed",
                    json!({"owner":"alice","view":"moments","open":open,"offset":0,"author":"me"}),
                )
                .unwrap()
        };
        let initial = read(true);
        assert_eq!(initial["posts"], json!([]));
        assert_eq!(initial["recipients"], json!([]));
        assert_eq!(initial["peers"], json!([]));
        let local = fixture
            .invoke(
                "moment_feed",
                json!({"owner":"alice","view":"moments","open":false,"offset":0,"includePeers":false}),
            )
            .unwrap();
        assert_eq!(local["peers"], json!([]));
        let write = |owner: &str| {
            fixture.invoke(
                "moment_write",
                json!({"owner":owner,"view":"moments","request":"op","audience":initial["audience"],"body":{"text":"private","images":[]}}),
            )
        };
        assert!(write("bob").is_err());
        write("alice").unwrap();
        let saved = read(false);
        assert_eq!(saved["posts"][0]["text"], "private");
        assert_eq!(saved["posts"][0]["owned"], true);
        fixture
            .invoke(
                "moment_write",
                json!({"owner":"alice","view":"moments","remove":saved["posts"][0]["id"]}),
            )
            .unwrap();
        assert_eq!(read(false)["posts"], json!([]));
        fixture
            .invoke("nearby_close", json!({"owner":"alice","view":"moments"}))
            .unwrap();
        assert!(write("alice").is_err());
    }

    #[test]
    fn registered_discussion_binds_view_consent_and_exact_write_intents() {
        use serde_json::json;
        let fixture = Fixture::new();
        let node = fixture.node.0.blocking_read().as_ref().unwrap().handle();
        node.set_forum_host_guard(|| true);
        let board = |open| {
            fixture
                .invoke(
                    "nearby_board",
                    json!({"owner":"alice","view":"forum","open":open}),
                )
                .unwrap()
        };
        board(true);
        let id = "01".repeat(16);
        let post = json!({"owner":"alice","view":"forum","id":id,"revision":0,"body":"Offline",
            "discussion":"lan"});
        fixture.invoke("nearby_write", post.clone()).unwrap();
        fixture.invoke("nearby_write", post.clone()).unwrap();
        let mut edit = post;
        edit["revision"] = json!(1);
        assert!(fixture.invoke("nearby_write", edit).is_err());
        let summary = board(false)["posts"][0].clone();
        let call = |owner: &str, view: &str, action: serde_json::Value| {
            fixture.invoke("nearby_discussion",
            json!({"owner":owner,"view":view,"authorKey":summary["author_key"],"id":id,"action":action}))
        };
        let read = || call("alice", "forum", json!({"kind":"read"})).unwrap();
        assert_eq!(read()["status"], "active");
        assert_eq!(read()["choices"]["participate"], false);
        let vote = json!({"kind":"vote","intent":"02".repeat(16),"liked":true,"reviewed":[]});
        assert!(call("alice", "forum", vote.clone()).is_err());
        assert!(read().get("likes").is_none());
        assert!(read().get("vote").is_none());
        let choices = json!({"kind":"choices","generation":read()["generation"],"choices":{"participate":true,"advertise":false}});
        assert!(call("bob", "forum", choices.clone()).is_err());
        assert!(call("alice", "retired", choices.clone()).is_err());
        call("alice", "forum", choices.clone()).unwrap();
        assert!(call("alice", "forum", choices).is_err());
        assert!(call("alice", "forum", vote).is_err());
        assert_eq!(read()["choices"]["participate"], true);
        assert!(read()["choices"].get("carry").is_none());
        let manage = |view: &str, action: serde_json::Value| {
            fixture.invoke(
                "nearby_relays",
                json!({"owner":"alice","view":view,"action":action}),
            )
        };
        let list = json!({"kind":"list","controls":true});
        assert!(manage("retired", list.clone()).is_err());
        let controls = manage("forum", list.clone()).unwrap();
        assert_eq!(controls["entries"][0]["grant"], read()["grant"]);
        assert_eq!(board(false)["sharing"], false);
        assert!(
            call(
                "alice",
                "forum",
                json!({"kind":"vote","intent":"03".repeat(16),"liked":false,"reviewed":[]})
            )
            .is_err()
        );
        let comment = json!({"kind":"comment","intent":"04".repeat(16),"text":"hello"});
        let op = call("alice", "forum", comment.clone()).unwrap();
        assert_eq!(call("alice", "forum", comment).unwrap(), op);
        call(
            "alice",
            "forum",
            json!({"kind":"comment","intent":"05".repeat(16),
            "text":"reply","reply_to":op["id"]}),
        )
        .unwrap();
        call(
            "alice",
            "forum",
            json!({"kind":"delete","intent":"06".repeat(16),"target":op["id"]}),
        )
        .unwrap();
        let page = read();
        let rows = page["comments"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .any(|r| r["deleted"] == true && r["text"].is_null())
        );
        assert!(rows.iter().any(|r| r["text"] == "reply"
            && r["parent"]["deleted"] == true
            && r["parent"]["excerpt"].is_null()));
        fixture
            .invoke(
                "nearby_write",
                json!({"owner":"alice","id":id,"revision":1,"body":null}),
            )
            .unwrap();
        assert_eq!(read()["status"], "closed");
        let controls = manage("forum", list.clone()).unwrap();
        manage(
            "forum",
            json!({"kind":"stop","grant":controls["entries"][0]["grant"],
            "generation":controls["generation"],"forget":false}),
        )
        .unwrap();
        assert_eq!(manage("forum", list.clone()).unwrap()["entries"], json!([]));
        fixture
            .invoke("nearby_close", json!({"owner":"alice","view":"forum"}))
            .unwrap();
        assert!(manage("forum", list).is_err());
        assert!(call("alice", "forum", json!({"kind":"read"})).is_err());
    }

    #[test]
    fn registered_nearby_posts_keep_local_edits_owner_scoped() {
        use serde_json::json;
        let fixture = Fixture::new();
        let open = json!({"owner":"alice","view":"first","open":true});
        let board = || {
            fixture
                .invoke("nearby_board", json!({"owner":"alice","view":"first"}))
                .unwrap()
        };
        assert_eq!(
            fixture.invoke("nearby_board", open.clone()).unwrap()["sharing"],
            false
        );
        assert!(
            fixture
                .invoke("nearby_write", json!({"owner":"bob","body":"wrong user"}))
                .is_err()
        );
        fixture
            .invoke("nearby_write", json!({"owner":"alice","body":"first post"}))
            .unwrap();
        let draft = json!({"owner":"alice","view":"first","change":{"kind":"draft","draft":"{}"}});
        fixture.invoke("nearby_personal", draft.clone()).unwrap();
        let mut wrong = draft.clone();
        wrong["owner"] = json!("bob");
        assert!(fixture.invoke("nearby_personal", wrong).is_err());
        assert_eq!(
            fixture.invoke("nearby_board", open.clone()).unwrap()["workspace"]["draft"],
            "{}"
        );
        let post = board()["posts"][0].clone();
        assert_eq!(post["carry"], false);
        let carry = json!({"owner":"alice","view":"first","change":{
            "kind":"carry", "device":post["device"], "id":post["id"], "revision":1, "enabled":true
        }});
        let mut stale = carry.clone();
        stale["view"] = json!("retired");
        assert!(fixture.invoke("nearby_personal", stale).is_err());
        assert_eq!(board()["posts"][0]["carry"], false);
        fixture.invoke("nearby_personal", carry).unwrap();
        assert_eq!(board()["posts"][0]["carry"], true);
        let read = json!({"owner":"alice","view":"first","device":post["device"],"id":post["id"]});
        assert_eq!(
            fixture.invoke("nearby_read", read.clone()).unwrap()["body"],
            "first post"
        );
        fixture
            .invoke(
                "nearby_write",
                json!({"owner":"alice","id":post["id"],"revision":1,"body":"edited"}),
            )
            .unwrap();
        assert!(
            fixture
                .invoke(
                    "nearby_write",
                    json!({"owner":"alice","id":post["id"],"revision":1,"body":"stale"})
                )
                .is_err()
        );
        fixture
            .invoke("nearby_share", json!({"owner":"alice","enabled":true}))
            .unwrap();
        assert_eq!(board()["scope"], "lan");
        fixture
            .invoke(
                "nearby_scope",
                json!({"owner":"alice","scope":"all_eligible"}),
            )
            .unwrap();
        assert_eq!(board()["scope"], "all_eligible");
        fixture.invoke("nearby_bookmark", read.clone()).unwrap();
        let saved = json!({"owner":"alice","author":post["author"],"id":post["id"]});
        let mut note = saved.clone();
        note["expected"] = json!("");
        note["note"] = json!("read later");
        assert_eq!(fixture.invoke("nearby_set_saved_note", note).unwrap(), true);
        assert_eq!(board()["sharing"], true);
        fixture
            .invoke(
                "nearby_write",
                json!({"owner":"alice","id":post["id"],"revision":2,"body":null}),
            )
            .unwrap();
        fixture
            .invoke("nearby_clear_cache", json!({"owner":"alice"}))
            .unwrap();
        let copy = fixture.invoke("nearby_favorite", saved.clone()).unwrap();
        assert_eq!(copy["withdrawn"], true);
        assert_eq!(copy["body"], "edited");
        assert_eq!(copy["note"], "read later");
        let mut remove = saved;
        remove["expectedNote"] = copy["note"].clone();
        remove["expectedCopy"] = json!([copy["saved_revision"], copy["saved_digest"]]);
        assert_eq!(
            fixture.invoke("nearby_remove_bookmark", remove).unwrap(),
            true
        );
        assert!(board()["posts"].as_array().unwrap().is_empty());
        assert!(fixture.invoke("nearby_read", read).is_err());
        fixture.invoke("nearby_close", open).unwrap();
        assert!(
            fixture
                .invoke("nearby_board", json!({"owner":"alice","view":"first"}))
                .is_err()
        );
    }

    struct Fixture {
        root: tempfile::TempDir,
        app_state: AppState,
        node: NodeState,
        webview: tauri::WebviewWindow<tauri::test::MockRuntime>,
        discovery_port: u16,
        // Held-state probes must not consume Tauri's shared IPC worker threads.
        // Kept alive until Drop has joined the actual node's retirement barrier.
        _background: Option<tokio::runtime::Runtime>,
    }

    impl Fixture {
        fn new() -> Self {
            Self::create(false)
        }

        fn create(authenticated: bool) -> Self {
            Self::create_prepared(authenticated, |_, _| {})
        }

        fn create_prepared(
            authenticated: bool,
            prepare: impl FnOnce(&std::path::Path, &str),
        ) -> Self {
            // Isolate background producers from deliberately stalled legacy
            // privacy callbacks, including regressions that retain a state writer,
            // so low-core runners can still execute registered logout.
            let background = authenticated.then(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap()
            });
            let password = if authenticated {
                "password-owner"
            } else {
                "pw"
            };
            let root = tempfile::tempdir().unwrap();
            let app_state = AppState::new(AuthService::new(Arc::new(IdentityManager::new(
                FileManager::new(root.path().to_owned()),
            ))));
            let owner = if authenticated {
                app_state
                    .auth_service()
                    .register("alice".into(), password.into(), "fixture".into())
                    .unwrap();
                let (user, _) = app_state
                    .auth_service()
                    .login("alice".into(), password.into())
                    .unwrap();
                user.user_id.clone()
            } else {
                app_state
                    .session()
                    .set("a".into(), user("alice"), "pw".into());
                "alice".into()
            };
            prepare(root.path(), &owner);
            let node = NodeState::empty();
            let app = tauri::test::mock_builder()
                .manage(app_state.clone())
                .manage(app_state.app_lock().clone())
                .manage(node.clone())
                .manage(crate::trust::TrustState::default())
                .manage(crate::avatars::AvatarsState::isolated(
                    root.path().to_owned(),
                ))
                .manage(crate::settings::SettingsState::isolated(
                    root.path().join("settings.json"),
                ))
                .invoke_handler(tauri::generate_handler![
                    crate::chat_commands::moment_feed,
                    crate::chat_commands::moment_write,
                    crate::chat_commands::moment_refresh,
                    crate::chat_commands::nearby_board,
                    crate::chat_commands::nearby_discussion,
                    crate::chat_commands::nearby_relays,
                    crate::chat_commands::nearby_personal,
                    crate::chat_commands::nearby_close,
                    crate::chat_commands::nearby_read,
                    crate::chat_commands::nearby_refresh,
                    crate::chat_commands::nearby_write,
                    crate::chat_commands::nearby_share,
                    crate::chat_commands::nearby_scope,
                    crate::chat_commands::nearby_bookmark,
                    crate::chat_commands::nearby_favorite,
                    crate::chat_commands::nearby_favorites,
                    crate::chat_commands::nearby_stop_saved_carry,
                    crate::chat_commands::nearby_remove_bookmark,
                    crate::chat_commands::nearby_cache_bytes,
                    crate::chat_commands::nearby_clear_cache,
                    crate::chat_commands::nearby_set_saved_note,
                    crate::chat_commands::nearby_conflicts,
                    crate::chat_commands::nearby_resolve,
                    crate::chat_commands::search,
                    crate::chat_commands::channel_history,
                    crate::chat_commands::read_file,
                    crate::chat_commands::read_media,
                    crate::chat_commands::read_media_preview,
                    crate::chat_commands::early_thumbnail,
                    crate::chat_commands::open_video_reader,
                    crate::chat_commands::activate_video_reader,
                    crate::chat_commands::close_video_reader,
                    crate::trust::mark_verified,
                    crate::trust::get_trust,
                    crate::avatars::get_avatars,
                    crate::avatars::set_avatar,
                    crate::avatars::publish_legacy_avatar_overrides,
                    crate::drafts::load_conversation_drafts,
                    crate::drafts::save_conversation_drafts,
                    crate::drafts::publish_legacy_conversation_drafts,
                    crate::account_documents::get_account_documents,
                    crate::account_documents::get_account_document_meta,
                    crate::account_documents::read_account_document,
                    crate::account_documents::reveal_private_note,
                    crate::account_documents::put_account_document,
                    crate::account_documents::remove_account_document,
                    crate::account_documents::mark_account_message_seen,
                    crate::account_documents::publish_legacy_account_controls,
                    crate::account_profile::get_account_profile,
                    crate::account_profile::save_account_bio,
                    crate::account_profile::set_personal_status,
                    crate::chat_commands::send_file_to_account,
                    crate::chat_commands::send_to_account,
                    crate::chat_commands::send_sticker,
                    crate::chat_commands::create_channel,
                    crate::chat_commands::channel_history,
                    crate::chat_commands::rescan_peers,
                    crate::chat_commands::probe_peer_endpoint,
                    crate::chat_commands::rename_channel,
                    crate::chat_commands::set_channel_replica_enabled,
                    crate::chat_commands::group_file_sharing_status,
                    crate::chat_commands::set_group_file_sharing_override,
                    crate::chat_commands::set_channel_history_policy,
                    crate::chat_commands::channel_metadata,
                    crate::chat_commands::set_channel_cover,
                    crate::chat_commands::set_channel_announcement,
                    crate::chat_commands::list_channels,
                    crate::chat_commands::get_presence,
                    crate::chat_commands::channel_members,
                    crate::chat_commands::channel_custody_statuses,
                    crate::chat_commands::add_channel_member,
                    crate::chat_commands::remove_channel_member,
                    crate::chat_commands::remove_channel_account_members,
                    crate::chat_commands::transfer_channel_owner,
                    crate::chat_commands::leave_channel,
                    crate::chat_commands::accept_channel_invite,
                    crate::chat_commands::dissolve_channel,
                    crate::chat_commands::send_channel_message,
                    crate::chat_commands::react_channel,
                    crate::chat_commands::send_dm,
                    crate::chat_commands::call_ice_servers,
                    crate::chat_commands::send_call_signal,
                    crate::chat_commands::group_voice_fanout_status,
                    crate::chat_commands::group_voice_fanout_candidates,
                    crate::chat_commands::group_voice_fanout_open,
                    crate::chat_commands::group_voice_fanout_connect,
                    crate::chat_commands::group_voice_fanout_send,
                    crate::chat_commands::group_voice_fanout_disconnect,
                    crate::chat_commands::group_voice_fanout_close,
                    crate::chat_commands::group_voice_media_grant,
                    crate::chat_commands::group_voice_media_retire,
                    crate::chat_commands::group_voice_envelope,
                    crate::chat_commands::group_voice_member,
                    crate::chat_commands::react_dm,
                    crate::chat_commands::react_account,
                    crate::chat_commands::delete_message,
                    crate::chat_commands::recall_message,
                    crate::chat_commands::recall_policy,
                    crate::chat_commands::change_recall_policy,
                    crate::chat_commands::clear_conversation,
                    crate::chat_commands::start_linking,
                    crate::chat_commands::stop_linking,
                    crate::chat_commands::link_device,
                    crate::chat_commands::rekey_account,
                    crate::chat_commands::publish_avatar,
                    crate::chat_commands::set_attachment_global_auto,
                    crate::chat_commands::set_attachment_contact_auto,
                    crate::chat_commands::set_attachment_group_auto,
                    crate::chat_commands::set_attachment_auto_limit,
                    crate::chat_commands::decide_attachment,
                    crate::chat_commands::file_statuses,
                    crate::chat_commands::group_attachment_receipts,
                    crate::chat_commands::send_file_dm,
                    crate::chat_commands::send_file_channel,
                    crate::chat_commands::save_file,
                    crate::chat_commands::save_file_to_dir,
                    crate::chat_commands::downloads::download_projection,
                    crate::chat_commands::write_camera_video,
                    crate::chat_commands::delete_temp_file,
                    crate::chat_commands::write_temp_file,
                    super::owner_create_channel,
                    super::owner_new_account_group_operation_id,
                    super::owner_personal_conversation_states,
                    super::owner_delete_left_channel,
                    super::owner_submit_account_group_control,
                    super::owner_submit_account_group_text,
                    super::owner_submit_account_group_sticker,
                    super::owner_submit_account_group_file,
                    super::owner_account_group_operation_status,
                    super::owner_list_account_group_operations,
                    super::owner_cancel_account_group_operation,
                    super::owner_search_recent,
                    super::owner_search_context,
                    super::owner_reaction_summaries,
                    super::owner_reveal_message,
                    super::owner_reveal_image,
                    crate::message_favorites::owner_list_message_favorites,
                    crate::message_favorites::owner_save_message_favorite,
                    crate::message_favorites::owner_edit_message_favorite,
                    crate::message_favorites::owner_remove_message_favorite,
                    crate::lan_review::owner_preview_lan_review,
                    crate::lan_review::owner_start_lan_review,
                    crate::lan_review::owner_revoke_lan_review,
                    crate::message_favorites::owner_inspect_message_favorites,
                    crate::message_favorites::owner_favorite_file_available,
                    crate::message_favorites::owner_favorite_storage,
                    crate::message_favorites::owner_favorite_file_status,
                    crate::message_favorites::owner_retain_favorite_file,
                    crate::message_favorites::owner_favorite_progress,
                    crate::message_favorites::owner_set_favorite_budget,
                    crate::message_favorites::owner_move_favorite_storage,
                    crate::message_favorites::owner_read_favorite_file,
                    crate::message_favorites::owner_save_favorite_file,
                    super::owner_node_identity,
                    super::owner_roster_observation,
                    super::owner_presence_if_groups_changed,
                    super::owner_startup_identity,
                    super::owner_enqueue_text,
                    super::owner_enqueue_channel_text,
                    super::owner_enqueue_channel_sticker,
                    super::owner_enqueue_channel_file,
                    super::owner_enqueue_sticker,
                    super::owner_enqueue_file,
                    super::owner_request_dm_repair,
                    super::owner_account_history,
                    super::owner_delivery_statuses,
                    crate::chat_commands::get_device_sync_policy,
                    crate::chat_commands::get_device_sync_status,
                    crate::chat_commands::get_device_hostnames,
                    crate::chat_commands::set_device_sync_category,
                    crate::chat_commands::get_account_preferences,
                    crate::chat_commands::set_account_preference,
                    crate::commands::logout,
                    crate::privacy_commands::get_privacy,
                    crate::privacy_commands::get_account_binding_changes,
                    crate::privacy_commands::accept_account_binding_change,
                    crate::privacy_commands::set_invisible,
                    crate::privacy_commands::set_privacy_allowed,
                    crate::privacy_commands::set_personal_privacy,
                    crate::privacy_commands::initiate_privacy_contact
                ])
                .build(tauri::test::mock_context(tauri::test::noop_assets()))
                .unwrap();
            let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
                .build()
                .unwrap();
            let reservation = reserve_discovery_port();
            let discovery_port = reservation.local_addr().unwrap().port();
            let startup = mesh_talk_core::node::NodeRuntime::start(
                root.path(),
                &owner,
                "Alice",
                password,
                discovery_port,
                |_| {},
                |_| {},
                |_| {},
                |_| {},
                |_| {},
            );
            let runtime = match background.as_ref() {
                Some(background) => background.block_on(startup),
                None => tauri::async_runtime::block_on(startup),
            }
            .unwrap();
            drop(reservation);
            *node.0.blocking_write() = Some(runtime);
            Self {
                root,
                app_state,
                node,
                webview,
                discovery_port,
                _background: background,
            }
        }

        fn invoke(
            &self,
            command: &str,
            body: serde_json::Value,
        ) -> Result<serde_json::Value, serde_json::Value> {
            invoke(&self.webview, command, body)
        }

        // Search limits need a realistic signed/persisted corpus, not hundreds
        // of repeated IPC admissions and best-effort network flushes. Keep the
        // registered send/search wiring in the calling tests with one IPC send.
        fn seed_channel_search_corpus(
            &self,
            channel: &serde_json::Value,
            text: &str,
            count: usize,
        ) {
            let channel =
                crate::chat_commands::parse_channel_id(channel.as_str().unwrap()).unwrap();
            let handle = self.node.0.blocking_read().as_ref().unwrap().handle();
            for _ in 0..count {
                handle
                    .enqueue_channel_message_reply_expiring_if(
                        channel,
                        text.as_bytes(),
                        None,
                        None,
                        |commit| commit(),
                    )
                    .unwrap();
            }
        }

        fn offline_peer(&self) -> String {
            use mesh_talk_core::{
                discovery::Announce,
                identity::{account::Account, device::DeviceIdentity},
            };
            let identity = DeviceIdentity::generate();
            let account = Account::generate();
            self.announce_peer(Announce::new_with_account(
                &identity,
                &account,
                "Offline target",
                1,
            ));
            account.account_id()
        }

        fn sync_documents(&self) -> [Vec<u8>; 2] {
            let guard = self.node.0.blocking_write();
            let runtime = guard.as_ref().unwrap();
            let directory = self
                .root
                .path()
                .join("accounts")
                .join(runtime.host_account_id().unwrap());
            [
                format!("account-sync-policy-{}.log", runtime.account_id()),
                format!("account-preferences-{}.log", runtime.account_id()),
            ]
            .map(|name| std::fs::read(directory.join(name)).unwrap())
        }

        fn announce_peer(&self, announce: mesh_talk_core::discovery::Announce) {
            self.announce_peer_with_sender(announce, |socket, bytes, destination| {
                socket.send_to(bytes, destination)
            });
        }

        fn announce_peer_with_sender(
            &self,
            announce: mesh_talk_core::discovery::Announce,
            mut send: impl FnMut(
                &std::net::UdpSocket,
                &[u8],
                std::net::SocketAddr,
            ) -> std::io::Result<usize>,
        ) {
            let uid = announce.public().user_id();
            // Signed discovery is real; this fixture deliberately has no accepting
            // remote node, so the automatic worker cannot produce a receipt.
            let bytes = mesh_talk_core::discovery::announce::encode(&announce);
            let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let destination =
                std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, self.discovery_port));
            tauri::async_runtime::block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    while self
                        .node
                        .0
                        .write()
                        .await
                        .as_ref()
                        .unwrap()
                        .peer_public(&uid)
                        .is_none()
                    {
                        // UDP delivery is not acknowledged by send_to. Repeat the
                        // signed fixture announcement until the roster observes
                        // it, without extending the existing setup deadline.
                        send(&socket, &bytes, destination).unwrap();
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("fixture peer was not observed within the discovery deadline");
            });
        }
    }

    #[test]
    fn discovery_fixture_retries_a_dropped_initial_announcement() {
        use mesh_talk_core::{
            discovery::Announce,
            identity::{account::Account, device::DeviceIdentity},
        };
        let fixture = Fixture::new();
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let mut attempts = 0;
        fixture.announce_peer_with_sender(
            Announce::new_with_account(&identity, &account, "Offline target", 1),
            |socket, bytes, destination| {
                attempts += 1;
                if attempts == 1 {
                    // UDP send success does not imply that a datagram arrived.
                    Ok(bytes.len())
                } else {
                    socket.send_to(bytes, destination)
                }
            },
        );
        assert!(
            attempts >= 2,
            "the initial announcement was deliberately dropped"
        );
    }

    #[test]
    fn registered_search_recent_and_exact_context_shapes() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let id = fixture
            .invoke(
                "owner_enqueue_text",
                serde_json::json!({"owner":"alice", "account":account, "text":"exact token"}),
            )
            .unwrap();
        let results = fixture
            .invoke(
                "owner_search_recent",
                serde_json::json!({"owner":"alice", "query":"exact token"}),
            )
            .unwrap();
        assert_eq!(
            results["coverage"],
            serde_json::json!({"scope":"recent-window","per_conversation_limit":2000,"result_limit":200,"truncated":false})
        );
        assert_eq!(results["hits"].as_array().unwrap().len(), 1);
        let reference = serde_json::json!({"kind":"account", "target":account, "message_id":id});
        assert_eq!(results["hits"][0]["reference"], reference);
        assert_eq!(results["hits"][0]["text"], "exact token");
        let context = fixture
            .invoke(
                "owner_search_context",
                serde_json::json!({"owner":"alice", "reference":reference}),
            )
            .unwrap();
        assert_eq!(context["status"], "found");
        assert_eq!(context["newer_entries"], 0);
        assert_eq!(results["hits"][0]["expires_at_ms"], serde_json::Value::Null);
        assert_eq!(context["reference"], reference);
        assert_eq!(context["messages"].as_array().unwrap().len(), 1);
        assert_eq!(context["messages"][0]["id"], id);
        for message_id in [
            serde_json::Value::Null,
            serde_json::json!("00".repeat(32)),
            serde_json::json!("ff".repeat(32)),
        ] {
            let reference =
                serde_json::json!({"kind":"account", "target":account,"message_id":message_id});
            assert_eq!(
                fixture
                    .invoke(
                        "owner_search_context",
                        serde_json::json!({"owner":"alice","reference":reference})
                    )
                    .unwrap(),
                serde_json::json!({"status":"unavailable","reference":reference,"messages":[],"newer_entries":null})
            );
        }
        let channel = fixture
            .invoke(
                "create_channel",
                serde_json::json!({"name":"Search channel", "memberAccountIds":[]}),
            )
            .unwrap();
        fixture
            .invoke(
                "send_channel_message",
                serde_json::json!({"channelId":channel,"text":"channel token"}),
            )
            .unwrap();
        let results = fixture
            .invoke(
                "owner_search_recent",
                serde_json::json!({"owner":"alice","query":"channel token"}),
            )
            .unwrap();
        assert_eq!(results["hits"][0]["reference"]["kind"], "channel");
        let context = fixture
            .invoke(
                "owner_search_context",
                serde_json::json!({"owner":"alice","reference":results["hits"][0]["reference"]}),
            )
            .unwrap();
        assert_eq!(context["status"], "found");
    }

    fn message_favorite_command_cases(owner: &str) -> Vec<(&'static str, serde_json::Value)> {
        vec![
            (
                "owner_inspect_message_favorites",
                serde_json::json!({"owner":owner,"source":{"kind":"account","target":"01".repeat(16),"message_ids":["01".repeat(32)]}}),
            ),
            (
                "owner_favorite_file_available",
                serde_json::json!({"owner":owner,"fileConv":"01".repeat(32)}),
            ),
            (
                "owner_read_favorite_file",
                serde_json::json!({"owner":owner,"fileConv":"01".repeat(32)}),
            ),
            (
                "owner_save_favorite_file",
                serde_json::json!({"owner":owner,"fileConv":"01".repeat(32),"dest":"/unused-test-output","toDirectory":false}),
            ),
            (
                "owner_list_message_favorites",
                serde_json::json!({"owner":owner,"query":"","offset":0,"limit":20}),
            ),
            (
                "owner_save_message_favorite",
                serde_json::json!({"owner":owner,"source":{"kind":"account","target":"01".repeat(16),"message_ids":["01".repeat(32)]},"metadata":{"title":"","description":"","notes":{}}}),
            ),
            (
                "owner_edit_message_favorite",
                serde_json::json!({"owner":owner,"id":"01".repeat(32),"expectedRevision":1,"expectedDeviceId":"01".repeat(16),"metadata":{"title":"","description":"","notes":{}}}),
            ),
            (
                "owner_remove_message_favorite",
                serde_json::json!({"owner":owner,"id":"01".repeat(32),"expectedRevision":1,"expectedDeviceId":"01".repeat(16)}),
            ),
        ]
    }

    #[test]
    fn private_note_index_requires_a_fresh_proof_for_exact_versions() {
        use base64::Engine;
        let fixture = Fixture::new();
        let (account, device) = {
            let guard = fixture.node.0.blocking_read();
            let runtime = guard.as_ref().unwrap();
            (
                runtime.account_id().to_owned(),
                runtime.user_id().to_owned(),
            )
        };
        let id = "ac".repeat(16);
        let key = serde_json::json!({"kind":"private_note","note_id":id,"source_device":device});
        let payload = serde_json::json!({"title":"private","body":"only after verification","protected":true,"clock":{},"state":"active","updated":1,"pinned":false});
        let meta=fixture.invoke("put_account_document",serde_json::json!({
            "owner":"alice","expectedAccount":account,"key":key,
            "payloadBase64":base64::engine::general_purpose::STANDARD.encode(payload.to_string()),"expected":null
        })).unwrap();
        let version = serde_json::json!({"writer_device":device,"revision":meta["revision"],"content_hash":meta["content_hash"]});
        let args = serde_json::json!({"owner":"alice","expectedAccount":account,"noteId":id,"versions":[version],"family":[version],"password":null});
        let reveal = |value| fixture.invoke("reveal_private_note", value);
        fixture
            .app_state
            .app_lock()
            .set_identity_verifier(|| Err(CommandError::Authentication("denied".into())));
        assert!(reveal(args.clone()).is_err());
        fixture
            .app_state
            .app_lock()
            .set_identity_verifier(|| Ok(()));
        assert_eq!(
            reveal(args.clone()).unwrap()[0]["body"],
            "only after verification"
        );
        let mut stale = args.clone();
        stale["versions"][0]["revision"] = serde_json::json!(999);
        fixture
            .app_state
            .app_lock()
            .set_identity_verifier(|| Ok(()));
        assert!(reveal(stale).is_err());
        let session = fixture.app_state.session().clone();
        fixture.app_state.app_lock().set_identity_verifier(move || {
            let info = session.get().unwrap();
            session.publish("replacement".into(), info.user, info.password);
            Ok(())
        });
        assert!(reveal(args).is_err());
    }

    #[test]
    fn registered_account_documents_preserve_account_scope_cas_and_queued_owner() {
        let fixture = Fixture::new();
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let key = serde_json::json!({"kind":"draft","conversation":{"kind":"account","id":"11".repeat(16)}});
        let body = serde_json::json!({"owner":"alice","expectedAccount":account,"key":key,"payloadBase64":"aGVsbG8=","expected":null});
        let first = fixture
            .invoke("put_account_document", body.clone())
            .unwrap();
        assert_eq!(first["content_len"], 5);
        assert!(
            fixture
                .invoke("put_account_document", body.clone())
                .is_err(),
            "create-only must preserve an existing version"
        );
        let mut other = body.clone();
        other["expectedAccount"] = serde_json::json!("22".repeat(16));
        assert_eq!(
            fixture.invoke("put_account_document", other).unwrap_err()["kind"],
            "authorization"
        );
        let meta = fixture
            .invoke(
                "get_account_document_meta",
                serde_json::json!({"owner":"alice","expectedAccount":account,"key":key}),
            )
            .unwrap();
        assert_eq!(meta, first);
        let (entered, captured) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
        let lifecycle = fixture.node.0.blocking_write();
        let webview = fixture.webview.clone();
        let pending = std::thread::spawn(move || invoke(&webview, "put_account_document", body));
        captured
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        fixture
            .app_state
            .session()
            .set("replacement".into(), user("alice"), "pw".into());
        drop(lifecycle);
        assert_eq!(
            pending.join().unwrap().unwrap_err()["kind"],
            "authorization"
        );
        *fixture.app_state.owner_command_captured.lock().unwrap() = None;
    }

    #[test]
    fn registered_account_group_operation_reads_preserve_account_scope() {
        let fixture = Fixture::new();
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let operation_id = "12".repeat(32);
        let status = fixture.invoke(
            "owner_account_group_operation_status",
            serde_json::json!({"owner":"alice", "expectedAccount":account, "operationId":operation_id}),
        ).expect("typed operation status must be a registered owner-scoped command");
        assert_eq!(status, serde_json::Value::Null);
        assert_eq!(fixture.invoke(
            "owner_list_account_group_operations",
            serde_json::json!({"owner":"alice", "expectedAccount":account, "pendingOnly":true, "limit":20}),
        ).unwrap(), serde_json::json!([]));
        assert_eq!(
            fixture
                .invoke(
                    "owner_personal_conversation_states",
                    serde_json::json!({"owner":"alice", "expectedAccount":account})
                )
                .unwrap(),
            serde_json::json!([])
        );
        for (command, body) in [
            (
                "owner_new_account_group_operation_id",
                serde_json::json!({}),
            ),
            (
                "owner_account_group_operation_status",
                serde_json::json!({"operationId":operation_id}),
            ),
            (
                "owner_list_account_group_operations",
                serde_json::json!({"pendingOnly":true, "limit":20}),
            ),
            (
                "owner_submit_account_group_control",
                serde_json::json!({"operationId":operation_id, "channelId":"34".repeat(32), "operation":{"kind":"rename","name":"Wrong account"}}),
            ),
            (
                "owner_cancel_account_group_operation",
                serde_json::json!({"operationId":operation_id}),
            ),
            (
                "owner_delete_left_channel",
                serde_json::json!({"channelId":"34".repeat(32)}),
            ),
            ("owner_personal_conversation_states", serde_json::json!({})),
        ] {
            let mut body = body;
            body["owner"] = serde_json::json!("alice");
            body["expectedAccount"] = serde_json::json!("00".repeat(16));
            assert_eq!(
                fixture.invoke(command, body).unwrap_err()["kind"],
                "authorization",
                "{command}"
            );
        }
    }

    #[test]
    fn registered_call_ice_config_requires_an_unlocked_session() {
        use tauri::Manager;
        let fixture = Fixture::new();
        let handle = fixture.webview.app_handle();
        crate::app_lock::lock_app(handle.state(), handle.state()).unwrap();
        assert_eq!(
            fixture
                .invoke("call_ice_servers", serde_json::json!({"owner":"alice"}))
                .unwrap_err()["kind"],
            "authorization"
        );
    }

    #[test]
    fn registered_call_ice_config_uses_only_the_enabled_site_source() {
        const CASE: &str = "MESH_TALK_TEST_CALL_ICE_CASE";
        let Some(case) = std::env::var_os(CASE) else {
            let root = tempfile::tempdir().unwrap();
            let config = root.path().join("ice.json");
            std::fs::write(&config, r#"[{"urls":["stun:localhost:3478"]}]"#).unwrap();
            let office = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let office_pin = format!(
                "0123456789abcdef0123456789abcdef@{}",
                office.local_addr().unwrap()
            );
            for case in [
                "file",
                "disabled",
                "lan-only",
                "directory",
                "office",
                "ambiguous",
                "unconfigured",
            ] {
                let mut child = std::process::Command::new(std::env::current_exe().unwrap());
                child.args(["--exact", "owner_commands::tests::registered_call_ice_config_uses_only_the_enabled_site_source", "--nocapture"])
                    .env(CASE, case)
                    .env_remove("MESH_TALK_CALL_ICE_CONFIG")
                    .env_remove("MESH_TALK_CALL_TURN_OFFICE");
                if matches!(case, "file" | "disabled" | "lan-only" | "ambiguous") {
                    child.env("MESH_TALK_CALL_ICE_CONFIG", &config);
                } else if case == "directory" {
                    child.env("MESH_TALK_CALL_ICE_CONFIG", root.path());
                }
                if matches!(case, "office" | "ambiguous") {
                    child.env("MESH_TALK_CALL_TURN_OFFICE", &office_pin);
                }
                let result = child.output().unwrap();
                assert!(
                    result.status.success(),
                    "{case}: {}{}",
                    String::from_utf8_lossy(&result.stdout),
                    String::from_utf8_lossy(&result.stderr)
                );
            }
            return;
        };
        let case = case.to_str().unwrap();
        let fixture = call_command_fixture(case != "disabled", case == "lan-only");
        let result = fixture.invoke("call_ice_servers", serde_json::json!({"owner":"alice"}));
        match case {
            "file" => assert_eq!(
                result.unwrap(),
                serde_json::json!([{"urls":["stun:localhost:3478"]}])
            ),
            "directory" | "ambiguous" => assert_eq!(result.unwrap_err()["kind"], "invalid-input"),
            _ => assert_eq!(result.unwrap(), serde_json::json!([])),
        }
    }

    fn call_command_fixture(enabled: bool, physical_lan_only: bool) -> Fixture {
        use tauri::Manager;
        let fixture = Fixture::create_prepared(false, |root, owner| {
            let path = crate::config_store::account_path(root, owner, "settings.json").unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(
                path,
                serde_json::json!({"calls_enabled":enabled,"physical_lan_only":physical_lan_only})
                    .to_string(),
            )
            .unwrap();
        });
        fixture
            .webview
            .state::<crate::settings::SettingsState>()
            .activate("alice")
            .unwrap();
        fixture
    }

    #[test]
    fn registered_group_voice_commands_enforce_scope_and_retire_handles() {
        use serde_json::json;
        let fixture = call_command_fixture(true, false);
        let group = fixture
            .invoke(
                "create_channel",
                json!({"name":"Conference IPC", "memberAccountIds":[]}),
            )
            .unwrap();
        let node = fixture.node.0.blocking_read().as_ref().unwrap().handle();
        node.set_relay_calls_enabled(true);
        let device = node.user_id();
        let meeting = "fixture-meeting";
        let stream = format!("{device}.00000000-0000-0000-0000-000000000001");
        let mut scope = json!({"owner":"alice","group":group,"meeting":meeting});
        assert_eq!(
            fixture
                .invoke("group_voice_fanout_candidates", scope.clone())
                .unwrap(),
            json!([device])
        );
        let mut status = scope.clone();
        status["automatic"] = json!(true);
        let observed = fixture
            .invoke("group_voice_fanout_status", status.clone())
            .unwrap();
        assert_eq!(observed["forwarding"], false);
        status["owner"] = json!("bob");
        assert!(fixture.invoke("group_voice_fanout_status", status).is_err());
        scope["meeting"] = json!("");
        assert_eq!(
            fixture
                .invoke("group_voice_fanout_candidates", scope.clone())
                .unwrap(),
            json!([])
        );
        scope["meeting"] = json!(meeting);

        let mut open = json!({"owner":"alice","group":group,"meeting":meeting,"stream":stream,"host":"office","subscribers":[device],"publisherDevice":"wrong"});
        assert_eq!(
            fixture
                .invoke("group_voice_fanout_open", open.clone())
                .unwrap_err()["kind"],
            "invalid-input"
        );
        open["publisherDevice"] = json!(device);
        assert_eq!(
            fixture
                .invoke("group_voice_fanout_open", open.clone())
                .unwrap_err()["kind"],
            "authorization"
        );
        open["host"] = json!(device);
        open["subscribers"] = json!([]);
        assert!(fixture.invoke("group_voice_fanout_open", open).is_err());
        assert!(fixture.invoke("group_voice_fanout_connect", json!({"owner":"alice","group":group,"meeting":meeting,"stream":stream,"ticket":"invalid","mode":"subscribe"})).is_err());
        assert!(
            fixture
                .invoke(
                    "group_voice_fanout_send",
                    json!({"owner":"alice","handle":"missing","sequence":1,"bytes":[1]})
                )
                .is_err()
        );
        fixture
            .invoke(
                "group_voice_fanout_disconnect",
                json!({"owner":"alice","handle":"missing"}),
            )
            .unwrap();
        fixture.invoke("group_voice_fanout_close", scope).unwrap();
        fixture
            .invoke(
                "group_voice_media_retire",
                json!({"owner":"alice","group":group,"meeting":meeting}),
            )
            .unwrap();
        assert_eq!(
            fixture
                .invoke(
                    "group_voice_member",
                    json!({"groupId": group,"deviceId":"invalid"})
                )
                .unwrap(),
            json!(null)
        );
        assert_eq!(
            fixture
                .invoke(
                    "group_voice_member",
                    json!({"groupId": group,"deviceId":device})
                )
                .unwrap(),
            json!(node.account_id())
        );
        assert!(fixture.invoke("group_voice_media_grant", json!({"owner":"alice","group":group,"grant":{"meeting":meeting,"connection":"leg","origin":device,"target":device,"ice":{"username":"test","password":"x"}}})).is_err());
        assert_eq!(fixture.invoke("group_voice_envelope", json!({"owner":"alice","request":{"group":group,"meeting":meeting,"peer":device,"direction":"open","data":"!"}})).unwrap_err()["kind"], "invalid-input");
        assert!(fixture.invoke("group_voice_envelope", json!({"owner":"alice","request":{"group":group,"meeting":meeting,"peer":"0123456789abcdef0123456789abcdef","direction":"seal","data":"{}"}})).is_err());
    }

    #[test]
    fn registered_owner_channel_creation_checks_account_and_session() {
        let fixture = Fixture::new();
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let created = fixture.invoke("owner_create_channel", serde_json::json!({
            "owner":"alice", "expectedAccount":account, "name":"Scoped creation", "memberAccountIds":[],
        })).expect("group creation must expose an explicit owner/account command");
        let id = created.as_str().unwrap();
        assert_eq!(id.len(), 64);
        let rows = fixture
            .invoke("list_channels", serde_json::json!({}))
            .unwrap();
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["channel_id"] == id)
            .unwrap();
        assert_eq!(row["account_access"]["account_id"], account);
        assert_eq!(row["account_access"]["role"], "owner");
        assert!(row["temporary"].is_null());
        let temporary_id = fixture.invoke("owner_create_channel", serde_json::json!({
            "owner":"alice", "expectedAccount":account, "name":"Temporary room", "memberAccountIds":[],
            "temporary":{"mode":"duration","duration_ms":60000},
        })).unwrap();
        let rows = fixture
            .invoke("list_channels", serde_json::json!({}))
            .unwrap();
        let room = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["channel_id"] == temporary_id)
            .unwrap();
        let rule = &room["temporary"];
        assert_eq!(
            rule["expires_at_ms"].as_u64().unwrap() - rule["created_at_ms"].as_u64().unwrap(),
            60000
        );
        assert_eq!(rule["hard_deadline_ms"], rule["expires_at_ms"]);
        assert!(rule["idle_ms"].is_null());
        let count = rows.as_array().unwrap().len();
        for (owner, expected_account) in [
            ("other", account.as_str()),
            ("alice", "00000000000000000000000000000000"),
        ] {
            let error = fixture.invoke("owner_create_channel", serde_json::json!({
                "owner":owner, "expectedAccount":expected_account, "name":"Must not create", "memberAccountIds":[],
            })).unwrap_err();
            assert_eq!(error["kind"], "authorization");
        }
        assert_eq!(
            fixture
                .node
                .0
                .blocking_read()
                .as_ref()
                .unwrap()
                .list_channels()
                .unwrap()
                .len(),
            count
        );
    }

    #[test]
    fn registered_account_group_operation_id_mint_is_scoped_and_has_no_admission() {
        let fixture = Fixture::new();
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let body = serde_json::json!({"owner":"alice", "expectedAccount":account});
        let mut ids = Vec::new();
        for _ in 0..2 {
            let value = fixture
                .invoke("owner_new_account_group_operation_id", body.clone())
                .expect("operation ID minting must be a registered owner-scoped command");
            let id =
                mesh_talk_core::node::AccountGroupOperationId::from_hex(value.as_str().unwrap())
                    .unwrap();
            assert!(
                fixture
                    .node
                    .0
                    .blocking_read()
                    .as_ref()
                    .unwrap()
                    .handle()
                    .account_group_operation_status(&account, id)
                    .unwrap()
                    .is_none(),
                "minting an ID must not admit an operation"
            );
            ids.push(id);
        }
        assert_ne!(ids[0], ids[1]);
        let error = fixture
            .invoke(
                "owner_new_account_group_operation_id",
                serde_json::json!({"owner":"alice", "expectedAccount":"00".repeat(16)}),
            )
            .unwrap_err();
        assert_eq!(error["kind"], "authorization");
    }

    #[test]
    fn personal_state_enumeration_uses_controls_without_reading_unrelated_inventory() {
        use mesh_talk_core::node::DocumentConversation;
        use tauri::Manager;
        let fixture = Fixture::new();
        let handle = fixture.node.0.blocking_read().as_ref().unwrap().handle();
        let account = handle.account_id();
        let peer = "ab".repeat(16);
        handle
            .delete_account_contact_if(&account, &peer, false, |commit| commit())
            .unwrap();
        let unrelated =
            tauri::async_runtime::block_on(handle.create_channel("Unrelated inventory", vec![]))
                .unwrap();
        let deleted =
            tauri::async_runtime::block_on(handle.create_channel("Deleted group", vec![])).unwrap();
        tauri::async_runtime::block_on(handle.dissolve_channel(deleted)).unwrap();
        handle
            .delete_left_group_if(&account, deleted, |commit| commit())
            .unwrap();
        // Positive control: read the real document published by maintenance.
        // Physical channel listing deliberately skips inventory bodies.
        // Synchronous reads here and in with_runtime execute on this test thread;
        // independently owned maintenance runs on the blocking pool.
        let inventory_key = mesh_talk_core::node::AccountDocumentKey::GroupInventory {
            channel: hex::encode(unrelated.as_bytes()),
            source_device: handle.user_id(),
        };
        let before = handle.test_group_inventory_body_read_count();
        tauri::async_runtime::block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    handle.account_document(&inventory_key).unwrap();
                    if handle.test_group_inventory_body_read_count() > before {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
            })
            .await
            .expect("normal publication must produce readable inventory");
        });
        let read_states = || {
            tauri::async_runtime::block_on(super::owner_personal_conversation_states(
                "alice".into(),
                account.clone(),
                fixture.webview.state::<AppState>(),
                fixture.webview.state::<NodeState>(),
            ))
            .unwrap()
        };
        for _ in 0..3 {
            let reads = handle.test_group_inventory_body_read_count();
            let states = serde_json::to_value(read_states()).unwrap();
            assert_eq!(
                handle.test_group_inventory_body_read_count(),
                reads,
                "personal-state enumeration must not hydrate unrelated inventory"
            );
            let rows = states.as_array().unwrap();
            let find = |conversation: DocumentConversation| {
                rows.iter()
                    .find(|row| row["conversation"] == serde_json::to_value(&conversation).unwrap())
            };
            assert_eq!(
                find(DocumentConversation::Account(peer.clone())).unwrap()["hidden"],
                true
            );
            assert_eq!(
                find(DocumentConversation::Channel(hex::encode(
                    deleted.as_bytes()
                )))
                .unwrap()["hidden"],
                true
            );
            assert!(
                find(DocumentConversation::Channel(hex::encode(
                    unrelated.as_bytes()
                )))
                .is_none()
            );
        }
        handle
            .reopen_account_conversation_if(&account, &peer, |commit| commit())
            .unwrap();
        let states = serde_json::to_value(read_states()).unwrap();
        assert!(
            states
                .as_array()
                .unwrap()
                .iter()
                .any(
                    |row| row["conversation"] == serde_json::json!({"kind":"account", "id":peer})
                        && row["hidden"] == false
                )
        );
        let registered = fixture
            .invoke(
                "owner_personal_conversation_states",
                serde_json::json!({"owner":"alice", "expectedAccount":account}),
            )
            .unwrap();
        assert_eq!(
            registered, states,
            "registered owner adapter retains the same state projection"
        );
    }

    #[test]
    fn registered_account_group_file_checks_account_before_reading_path() {
        let fixture = Fixture::new();
        let error = fixture
            .invoke(
                "owner_submit_account_group_file",
                serde_json::json!({
                    "owner": "alice", "expectedAccount": "00".repeat(16),
                    "operationId": "12".repeat(32), "channelId": "34".repeat(32),
                    "path": "/missing-must-not-read", "media": false,
                }),
            )
            .unwrap_err();
        assert_eq!(error["kind"], "authorization");
        assert!(error.to_string().contains("account changed"));
    }

    #[test]
    fn registered_account_group_operations_reject_queued_logout() {
        for command in [
            "owner_create_channel",
            "owner_delete_left_channel",
            "owner_personal_conversation_states",
            "owner_new_account_group_operation_id",
            "owner_submit_account_group_control",
            "owner_submit_account_group_text",
            "owner_submit_account_group_sticker",
            "owner_submit_account_group_file",
            "owner_account_group_operation_status",
            "owner_list_account_group_operations",
            "owner_cancel_account_group_operation",
        ] {
            let fixture = Fixture::new();
            let account = fixture
                .node
                .0
                .blocking_read()
                .as_ref()
                .unwrap()
                .account_id()
                .to_owned();
            let mut body = serde_json::json!({"owner":"alice", "expectedAccount":account});
            match command {
                "owner_create_channel" => {
                    body["name"] = serde_json::json!("Must not create");
                    body["memberAccountIds"] = serde_json::json!([]);
                }

                "owner_delete_left_channel" => {
                    body["channelId"] = serde_json::json!("34".repeat(32));
                }
                "owner_new_account_group_operation_id" | "owner_personal_conversation_states" => {}
                "owner_submit_account_group_control" => {
                    body["operationId"] = serde_json::json!("12".repeat(32));
                    body["channelId"] = serde_json::json!("34".repeat(32));
                    body["operation"] =
                        serde_json::json!({"kind":"rename","name":"Must not admit"});
                }
                "owner_submit_account_group_file" => {
                    body["operationId"] = serde_json::json!("12".repeat(32));
                    body["channelId"] = serde_json::json!("34".repeat(32));
                    body["path"] = serde_json::json!("/missing-must-not-read");
                    body["media"] = serde_json::json!(false);
                }
                "owner_submit_account_group_text" | "owner_submit_account_group_sticker" => {
                    body["operationId"] = serde_json::json!("12".repeat(32));
                    body["channelId"] = serde_json::json!("34".repeat(32));
                    if command == "owner_submit_account_group_text" {
                        body["text"] = serde_json::json!("Must not admit");
                    } else {
                        body["stickerId"] = serde_json::json!("1f602");
                        body["fallback"] = serde_json::json!("😂");
                    }
                }
                "owner_list_account_group_operations" => {
                    body["pendingOnly"] = serde_json::json!(true);
                    body["limit"] = serde_json::json!(20);
                }
                _ => body["operationId"] = serde_json::json!("12".repeat(32)),
            }
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
            let lifecycle = fixture.node.0.blocking_write();
            let webview = fixture.webview.clone();
            let pending = std::thread::spawn(move || invoke(&webview, command, body));
            let captured = entered_rx.recv_timeout(std::time::Duration::from_secs(2));
            fixture.app_state.session().clear();
            drop(lifecycle);
            let result = pending.join().unwrap();
            assert!(
                captured.is_ok(),
                "{command} must capture authority before waiting"
            );
            assert_eq!(result.unwrap_err()["kind"], "authorization", "{command}");
            assert!(
                fixture
                    .node
                    .0
                    .blocking_read()
                    .as_ref()
                    .unwrap()
                    .handle()
                    .account_group_operation_status(
                        &account,
                        mesh_talk_core::node::AccountGroupOperationId::new([0x12; 32])
                    )
                    .unwrap()
                    .is_none(),
                "retired {command} cannot create an operation"
            );
        }
    }

    #[test]
    fn registered_account_group_access_keeps_owner_role_when_its_source_is_offline() {
        use mesh_talk_core::{
            channel::{ChannelMeta, new_channel_id},
            eventlog::{Event, EventKind, PersistentEventLog},
            identity::{account::Account, account_keystore, device::DeviceIdentity, keystore},
            node::{
                AccountDocumentDomain, AccountDocumentKey, AccountGroupRole, DocumentConversation,
                NodeRuntime,
            },
        };
        let id = new_channel_id();
        let source_device = DeviceIdentity::generate();
        let external = DeviceIdentity::generate();
        let account = Account::generate();
        let fixture = Fixture::create_prepared(false, |root, owner| {
            let source_root = tempfile::tempdir().unwrap();
            let source_dir = source_root.path().join("accounts/source");
            let target_dir = root.join("accounts").join(owner);
            std::fs::create_dir_all(&source_dir).unwrap();
            std::fs::create_dir_all(&target_dir).unwrap();
            keystore::save(&source_dir.join("identity.keystore"), "pw", &source_device).unwrap();
            account_keystore::save(&source_dir.join("account.keystore"), "pw", &account).unwrap();
            account_keystore::save(&target_dir.join("account.keystore"), "pw", &account).unwrap();
            let mut log = PersistentEventLog::open(&source_dir.join("messages.log"), "pw").unwrap();
            log.append_durable(Event::new(
                &source_device,
                id,
                1,
                vec![],
                1,
                1,
                EventKind::MembershipChange,
                ChannelMeta {
                    name: "Account owner fixture".into(),
                    members: vec![source_device.public(), external.public()],
                    epoch: 0,
                    owner: source_device.public().user_id(),
                }
                .encode(),
            ))
            .unwrap();
            drop(log);
            let reservation = reserve_discovery_port();
            let source = tauri::async_runtime::block_on(NodeRuntime::start(
                source_root.path(),
                "source",
                "Source",
                "pw",
                reservation.local_addr().unwrap().port(),
                |_| {},
                |_| {},
                |_| {},
                |_| {},
                |_| {},
            ))
            .unwrap();
            drop(reservation);
            tauri::async_runtime::block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    while source
                        .handle()
                        .account_documents(AccountDocumentDomain::GroupControl, None, 64)
                        .unwrap()
                        .items
                        .is_empty()
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                assert_eq!(
                    source.handle().account_group_access(id).unwrap().role,
                    AccountGroupRole::Owner
                );
                source
                    .handle()
                    .set_channel_history_policy(id, mesh_talk_core::channel::HistoryPolicy::LastTen)
                    .await
                    .unwrap();
                source
                    .handle()
                    .put_account_document_if(
                        AccountDocumentKey::Draft {
                            conversation: DocumentConversation::Account(account.account_id()),
                        },
                        b"synthetic policy observation wake".to_vec(),
                        None,
                        |commit| commit(),
                    )
                    .unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    loop {
                        let published = source
                            .handle()
                            .account_documents(AccountDocumentDomain::GroupInventory, None, 64)
                            .unwrap()
                            .items;
                        if published.iter().any(|meta| {
                            source
                                .handle()
                                .account_document(&meta.key)
                                .unwrap()
                                .is_some_and(|document| {
                                    serde_json::from_slice::<serde_json::Value>(document.payload())
                                        .unwrap()["directory"]["history_policy"]
                                        == "last_ten"
                                })
                        }) {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                source.stop().await;
            });
            fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
                if from.is_dir() {
                    std::fs::create_dir_all(to).unwrap();
                    for entry in std::fs::read_dir(from).unwrap() {
                        let entry = entry.unwrap();
                        copy_tree(&entry.path(), &to.join(entry.file_name()));
                    }
                } else {
                    std::fs::copy(from, to).unwrap();
                }
            }
            for entry in std::fs::read_dir(&source_dir).unwrap() {
                let entry = entry.unwrap();
                if entry
                    .file_name()
                    .to_str()
                    .unwrap()
                    .starts_with("account-document")
                {
                    copy_tree(&entry.path(), &target_dir.join(entry.file_name()));
                }
            }
        });
        let rows = fixture
            .invoke("list_channels", serde_json::json!({}))
            .unwrap();
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["channel_id"] == hex::encode(id.as_bytes()))
            .unwrap();
        assert_eq!(row["owner"], source_device.public().user_id());
        assert_eq!(row["shared_reference"], true);
        assert_eq!(row["account_access"]["account_id"], account.account_id());
        assert_eq!(row["account_access"]["role"], "owner");
        assert_eq!(
            row["account_access"]["execution"]["kind"],
            "waiting_for_device"
        );
        let members = fixture
            .invoke(
                "channel_members",
                serde_json::json!({"channelId": hex::encode(id.as_bytes())}),
            )
            .unwrap();
        assert_eq!(members["account_access"], row["account_access"]);
        assert_eq!(row["directory_reconciling"], false);
        assert_eq!(members["directory_reconciling"], false);
        assert_eq!(members["history_policy_known"], true);
        assert_eq!(
            members["history_policy"], "last_ten",
            "reference displays the source's observed policy, not an invented local Off default"
        );
        // Observation projects account permission without inventing a public
        // membership for this device or routing an action through an old API.
        assert_eq!(row["can_manage"], false);
        assert!(
            fixture
                .node
                .0
                .blocking_read()
                .as_ref()
                .unwrap()
                .channel_members(id)
                .is_empty()
        );
    }

    #[test]
    fn registered_group_inventory_projects_reference_and_rejects_queued_retirement() {
        use mesh_talk_core::{
            channel::{ChannelMeta, new_channel_id},
            eventlog::{Event, EventKind, PersistentEventLog},
            identity::{account::Account, account_keystore, device::DeviceIdentity, keystore},
            node::{AccountDocumentDomain, AccountDocumentKey, DocumentConversation, NodeRuntime},
        };
        use tauri::Manager;
        let id = new_channel_id();
        let legacy_owner = DeviceIdentity::generate();
        let source_device = DeviceIdentity::generate();
        let account = Account::generate();
        let relay = DeviceIdentity::generate();
        let fixture = Fixture::create_prepared(false, |root, owner| {
            let source_root = tempfile::tempdir().unwrap();
            let source_dir = source_root.path().join("accounts/source");
            let target_dir = root.join("accounts").join(owner);
            std::fs::create_dir_all(&source_dir).unwrap();
            std::fs::create_dir_all(&target_dir).unwrap();
            keystore::save(&source_dir.join("identity.keystore"), "pw", &source_device).unwrap();
            account_keystore::save(&source_dir.join("account.keystore"), "pw", &account).unwrap();
            account_keystore::save(&target_dir.join("account.keystore"), "pw", &account).unwrap();
            let mut log = PersistentEventLog::open(&source_dir.join("messages.log"), "pw").unwrap();
            log.append_durable(Event::new(
                &legacy_owner,
                id,
                1,
                vec![],
                1,
                1,
                EventKind::MembershipChange,
                ChannelMeta {
                    name: "Account inventory fixture".into(),
                    members: vec![
                        legacy_owner.public(),
                        source_device.public(),
                        relay.public(),
                    ],
                    epoch: 0,
                    owner: legacy_owner.public().user_id(),
                }
                .encode(),
            ))
            .unwrap();
            drop(log);
            let reservation = reserve_discovery_port();
            let source = tauri::async_runtime::block_on(NodeRuntime::start(
                source_root.path(),
                "source",
                "Source",
                "pw",
                reservation.local_addr().unwrap().port(),
                |_| {},
                |_| {},
                |_| {},
                |_| {},
                |_| {},
            ))
            .unwrap();
            drop(reservation);
            // Reuse the fixture's real signed discovery seam for a legacy
            // infrastructure member; no proof or inventory record is fabricated.
            let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            socket
                .send_to(
                    &mesh_talk_core::discovery::announce::encode(
                        &mesh_talk_core::discovery::Announce::new_post_office(
                            &relay, "Relay", 4242,
                        ),
                    ),
                    (std::net::Ipv4Addr::LOCALHOST, source.discovery_port()),
                )
                .unwrap();
            tauri::async_runtime::block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    while !source.handle().device_is_post_office(&relay.public()) {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                source
                    .handle()
                    .put_account_document_if(
                        AccountDocumentKey::Draft {
                            conversation: DocumentConversation::Account(account.account_id()),
                        },
                        b"synthetic inventory wake".to_vec(),
                        None,
                        |commit| commit(),
                    )
                    .unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    while source
                        .handle()
                        .account_documents(AccountDocumentDomain::GroupInventory, None, 64)
                        .unwrap()
                        .items
                        .first()
                        .and_then(|meta| source.handle().account_document(&meta.key).unwrap())
                        .is_none_or(|document| {
                            serde_json::from_slice::<serde_json::Value>(document.payload()).unwrap()
                                ["member_count"]
                                != 2
                        })
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                source.stop().await;
            });
            // Reopen a real account-private metadata artifact produced by the
            // source worker. No membership/key event is installed on the target.
            fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
                if from.is_dir() {
                    std::fs::create_dir_all(to).unwrap();
                    for entry in std::fs::read_dir(from).unwrap() {
                        let entry = entry.unwrap();
                        copy_tree(&entry.path(), &to.join(entry.file_name()));
                    }
                } else {
                    std::fs::copy(from, to).unwrap();
                }
            }
            for entry in std::fs::read_dir(&source_dir).unwrap() {
                let entry = entry.unwrap();
                if entry
                    .file_name()
                    .to_str()
                    .unwrap()
                    .starts_with("account-document")
                {
                    copy_tree(&entry.path(), &target_dir.join(entry.file_name()));
                }
            }
        });
        let rows = fixture
            .invoke("list_channels", serde_json::json!({}))
            .unwrap();
        let reference = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["channel_id"] == hex::encode(id.as_bytes()))
            .unwrap();
        assert_eq!(reference["name"], "Account inventory fixture");
        assert_eq!(reference["shared_reference"], true);
        assert!(reference.get("previous_account").unwrap().is_null());
        assert_eq!(reference["legacy_membership"], true);
        assert_eq!(reference["archived"], true);
        assert_eq!(reference["can_manage"], false);
        assert_eq!(reference["member_count"], 2);
        let body = serde_json::json!({"channelId":hex::encode(id.as_bytes())});
        let members = fixture.invoke("channel_members", body.clone()).unwrap();
        assert_eq!(members["owner"], legacy_owner.public().user_id());
        assert_eq!(members["members"].as_array().unwrap().len(), 2);
        assert_eq!(members["can_manage"], false);
        let presence = fixture
            .invoke("get_presence", serde_json::json!({}))
            .unwrap();
        let group_presence = &presence[hex::encode(id.as_bytes())];
        assert_eq!(group_presence["member_count"], 1);
        assert_eq!(group_presence["unbound_member_count"], 1);
        assert_eq!(group_presence["online_count"], 1);
        for (command, extra) in [
            (
                "set_channel_history_policy",
                serde_json::json!({"policy":"off"}),
            ),
            (
                "set_channel_replica_enabled",
                serde_json::json!({"enabled":true}),
            ),
            ("leave_channel", serde_json::json!({})),
        ] {
            let mut input = extra;
            input["channelId"] = serde_json::json!(hex::encode(id.as_bytes()));
            assert!(
                fixture.invoke(command, input).is_err(),
                "descriptive references cannot authorize {command}"
            );
        }
        assert!(
            fixture
                .node
                .0
                .blocking_read()
                .as_ref()
                .unwrap()
                .channel_members(id)
                .is_empty()
        );
        for (command, input) in [
            ("list_channels", serde_json::json!({})),
            ("channel_members", body),
        ] {
            for lock in [true, false] {
                fixture.app_state.app_lock().clear();
                let (entered, captured) = std::sync::mpsc::channel();
                *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
                let lifecycle = fixture.node.0.blocking_write();
                let webview = fixture.webview.clone();
                let input = input.clone();
                let pending = std::thread::spawn(move || invoke(&webview, command, input));
                captured
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap();
                if lock {
                    crate::app_lock::lock_app(
                        fixture.webview.state::<AppState>(),
                        fixture.webview.state::<crate::app_lock::AppLock>(),
                    )
                    .unwrap();
                } else {
                    fixture.app_state.session().set(
                        "replacement".into(),
                        user("alice"),
                        "pw".into(),
                    );
                }
                drop(lifecycle);
                assert_eq!(
                    pending.join().unwrap().unwrap_err()["kind"],
                    "authorization"
                );
                *fixture.app_state.owner_command_captured.lock().unwrap() = None;
            }
        }
    }

    #[test]
    fn registered_channel_custody_rejects_lock_and_queued_session_replacement() {
        use tauri::Manager;
        let fixture = Fixture::new();
        let body = serde_json::json!({"channelId":"11".repeat(32),"ids":["22".repeat(32)]});
        assert_eq!(
            fixture
                .invoke("channel_custody_statuses", body.clone())
                .unwrap(),
            serde_json::json!([])
        );
        for lock in [true, false] {
            fixture.app_state.app_lock().clear();
            let (entered, captured) = std::sync::mpsc::channel();
            *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
            let lifecycle = fixture.node.0.blocking_write();
            let webview = fixture.webview.clone();
            let input = body.clone();
            let pending =
                std::thread::spawn(move || invoke(&webview, "channel_custody_statuses", input));
            captured
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            if lock {
                crate::app_lock::lock_app(
                    fixture.webview.state::<AppState>(),
                    fixture.webview.state::<crate::app_lock::AppLock>(),
                )
                .unwrap();
            } else {
                fixture
                    .app_state
                    .session()
                    .set("replacement".into(), user("alice"), "pw".into());
            }
            drop(lifecycle);
            assert_eq!(
                pending.join().unwrap().unwrap_err()["kind"],
                "authorization"
            );
            *fixture.app_state.owner_command_captured.lock().unwrap() = None;
        }
        fixture.app_state.app_lock().clear();
        fixture
            .app_state
            .session()
            .set("foreign".into(), user("bob"), "pw".into());
        assert_eq!(
            fixture
                .invoke("channel_custody_statuses", body)
                .unwrap_err()["kind"],
            "authorization"
        );
    }

    #[test]
    fn held_channel_custody_read_does_not_block_session_and_rejects_authority_change() {
        use std::time::Duration;
        use tauri::Manager;
        for lock in [true, false] {
            let fixture = Fixture::new();
            let (entered, running) = std::sync::mpsc::channel();
            let (release, released) = std::sync::mpsc::channel();
            let released = std::sync::Mutex::new(released);
            *fixture.app_state.custody_observation_hook.lock().unwrap() =
                Some(Box::new(move || {
                    entered.send(()).unwrap();
                    released
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                }));
            let webview = fixture.webview.clone();
            let query = std::thread::spawn(move || {
                invoke(
                    &webview,
                    "channel_custody_statuses",
                    serde_json::json!({"channelId":"11".repeat(32),"ids":["22".repeat(32)]}),
                )
            });
            running.recv_timeout(Duration::from_secs(5)).unwrap();
            let webview = fixture.webview.clone();
            let app = fixture.app_state.clone();
            let (changed, observed) = std::sync::mpsc::channel();
            let change = std::thread::spawn(move || {
                if lock {
                    crate::app_lock::lock_app(
                        webview.state::<AppState>(),
                        webview.state::<crate::app_lock::AppLock>(),
                    )
                    .unwrap();
                    // A transient lock must fence an older query even after unlock.
                    app.app_lock().clear();
                } else {
                    app.session()
                        .set("replacement".into(), user("alice"), "pw".into());
                }
                changed.send(()).unwrap();
            });
            let responsive = observed.recv_timeout(Duration::from_secs(2));
            release.send(()).unwrap();
            change.join().unwrap();
            responsive.expect("desktop authority should be available during custody reads");
            assert_eq!(query.join().unwrap().unwrap_err()["kind"], "authorization");
        }
    }

    #[test]
    fn registered_group_control_requires_typed_access_for_every_generic_document_command() {
        let fixture = Fixture::new();
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let key = serde_json::json!({
            "kind":"group_control",
            "channel":"22".repeat(32),
            "source_device":"44".repeat(16),
        });
        for command in [
            "get_account_documents",
            "get_account_document_meta",
            "read_account_document",
            "put_account_document",
            "remove_account_document",
        ] {
            let result = fixture.invoke(
                command,
                serde_json::json!({
                    "owner":"alice",
                    "expectedAccount":account,
                    "domain":"group_control",
                    "key":key,
                    "after":null,
                    "limit":64,
                    "payloadBase64":"e30=",
                    "expected":{
                        "revision":1,
                        "writer_device":"44".repeat(16),
                        "content_hash":vec![0u8;32],
                    },
                }),
            );
            assert_eq!(
                result.unwrap_err()["kind"],
                "authorization",
                "private group controls require the typed facade: {command}",
            );
        }
    }

    #[test]
    fn registered_video_reader_serves_only_accepted_ranges_in_the_owning_window() {
        use mesh_talk_core::file::FileKind;
        use tauri::{Manager, http::Request};
        let sender = Fixture::new();
        let receiver = Fixture::new();
        let link = |f: &Fixture| {
            let state = f.node.0.blocking_read();
            let runtime = state.as_ref().unwrap();
            let handle = runtime.handle();
            let announcement = handle.signed_announce("fixture", runtime.listen_tcp_port());
            (handle, announcement)
        };
        let (source, source_ad) = link(&sender);
        let (target, target_ad) = link(&receiver);
        receiver.announce_peer(source_ad);
        sender.announce_peer(target_ad);
        target.set_attachment_global_auto(false).unwrap();
        let path = sender.root.path().join("sample.mp4");
        let bytes: Vec<u8> = (0..65536).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = tauri::async_runtime::block_on(async {
            let (_, file) = source
                .enqueue_file_to_account(&target.account_id(), &path, FileKind::File)
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(20), async {
                while target.attachment_consent_status(file).unwrap().is_none() {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("incoming video offer");
            file
        });
        let args = serde_json::json!({"fileConv":hex::encode(file.as_bytes())});
        assert!(receiver.invoke("open_video_reader", args.clone()).is_err());
        target.decide_attachment(file, true).unwrap();
        assert!(receiver.invoke("early_thumbnail", args.clone()).is_err());
        let token = receiver
            .invoke("open_video_reader", args)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        let request = |window: &str, method: &str, range: &str| {
            let req = Request::builder()
                .method(method)
                .header("Range", range)
                .body(Vec::new())
                .unwrap();
            tauri::async_runtime::block_on(crate::chat_commands::test_video_response(
                &receiver.app_state,
                &receiver.node,
                &token,
                window,
                req,
            ))
        };
        assert!(request("other", "GET", "bytes=0-3").is_err());
        assert!(request("main", "POST", "bytes=0-3").is_err());
        let invalid = request("main", "GET", "bytes=65536-").unwrap();
        assert_eq!(invalid.status(), 416);
        assert_eq!(invalid.headers()["content-range"], "bytes */65536");
        let head = request("main", "HEAD", "bytes=0-").unwrap();
        assert!(head.body().is_empty());
        assert_eq!(head.headers()["content-length"], "65536");
        assert_eq!(head.headers()["content-type"], "video/mp4");
        // Consent starts the receiver's background download. HEAD checks
        // authority and metadata only. Make this window/range test independent
        // of a competing network pull. The core progressive test separately
        // requires remote range reads with zero retained chunks.
        tauri::async_runtime::block_on(async {
            let mut changes = target.subscribe_file_changes();
            tokio::time::timeout(std::time::Duration::from_secs(20), async {
                while !target.file_ready_to_save(file).unwrap() {
                    changes.changed().await.unwrap();
                }
            })
            .await
            .expect("accepted video bytes were not received");
        });
        let read = request("main", "GET", "bytes=11-33").unwrap();
        assert_eq!(read.status(), 206);
        assert_eq!(read.headers()["content-range"], "bytes 11-33/65536");
        assert_eq!(read.headers()["cache-control"], "no-store");
        assert_eq!(read.body().as_slice(), &bytes[11..34]);
        let args = serde_json::json!({"token":token});
        receiver
            .invoke("activate_video_reader", args.clone())
            .unwrap();
        assert_eq!(
            request("main", "GET", "bytes=-8")
                .unwrap()
                .body()
                .as_slice(),
            &bytes[65528..]
        );
        receiver.invoke("close_video_reader", args.clone()).unwrap();
        assert!(request("main", "GET", "bytes=0-3").is_err());
        assert!(receiver.invoke("activate_video_reader", args).is_err());
        crate::app_lock::lock_app(
            receiver.webview.state::<AppState>(),
            receiver.webview.state::<crate::app_lock::AppLock>(),
        )
        .unwrap();
        assert!(request("main", "HEAD", "bytes=0-").is_err());
    }

    #[test]
    fn registered_group_attachment_receipts_require_current_owner_and_valid_selection() {
        use tauri::Manager;
        let fixture = Fixture::new();
        let valid = serde_json::json!({
            "owner": "alice", "fileConv": "12".repeat(32), "manifest": "34".repeat(32),
            "cursor": null,
        });
        let empty = fixture
            .invoke("group_attachment_receipts", valid.clone())
            .unwrap();
        assert_eq!(
            empty,
            serde_json::json!({"entries": [], "next_cursor": null})
        );
        let mut direct = valid.clone();
        direct["direct"] = serde_json::json!(true);
        assert_eq!(
            fixture
                .invoke("group_attachment_receipts", direct.clone())
                .unwrap(),
            empty
        );
        direct["owner"] = serde_json::json!("replacement");
        assert_eq!(
            fixture
                .invoke("group_attachment_receipts", direct)
                .unwrap_err()["kind"],
            "authorization"
        );
        let mut wrong_owner = valid.clone();
        wrong_owner["owner"] = serde_json::json!("replacement");
        assert_eq!(
            fixture
                .invoke("group_attachment_receipts", wrong_owner)
                .unwrap_err()["kind"],
            "authorization"
        );
        let mut malformed_cursor = valid.clone();
        malformed_cursor["cursor"] = serde_json::json!("00".repeat(33));
        assert_eq!(
            fixture
                .invoke("group_attachment_receipts", malformed_cursor)
                .unwrap_err()["kind"],
            "invalid-input"
        );
        crate::app_lock::lock_app(
            fixture.webview.state::<AppState>(),
            fixture.webview.state::<crate::app_lock::AppLock>(),
        )
        .unwrap();
        assert_eq!(
            fixture
                .invoke("group_attachment_receipts", valid)
                .unwrap_err()["kind"],
            "authorization"
        );
    }

    #[test]
    fn registered_group_file_sharing_override_requires_current_unlocked_runtime_and_cost() {
        use mesh_talk_core::node::NetworkCost;
        use tauri::Manager;
        let fixture = Fixture::new();
        let handle = fixture.node.0.blocking_read().as_ref().unwrap().handle();
        handle.set_network_cost(NetworkCost::Restricted);
        let snapshot = || {
            fixture.invoke(
                "group_file_sharing_status",
                serde_json::json!({"owner":"alice"}),
            )
        };
        assert_eq!(snapshot().unwrap()["activity"]["history"], 0);
        handle.toggle_assistance_pause();
        assert!(
            snapshot().unwrap()["activity"]["pause_until"]
                .as_u64()
                .unwrap()
                > 0
        );
        handle.toggle_assistance_pause();
        assert_eq!(snapshot().unwrap()["activity"]["pause_until"], 0);
        let body = serde_json::json!({"owner":"alice","networkCost":"restricted","enabled":true});
        fixture
            .invoke("set_group_file_sharing_override", body.clone())
            .unwrap();
        assert!(handle.group_file_sharing_status().override_enabled);
        handle.set_network_cost(NetworkCost::Unknown);
        assert!(
            fixture
                .invoke("set_group_file_sharing_override", body.clone())
                .is_err()
        );
        assert!(handle.group_file_sharing_status().paused);
        handle.set_network_cost(NetworkCost::Restricted);
        crate::app_lock::lock_app(
            fixture.webview.state::<AppState>(),
            fixture.webview.state::<crate::app_lock::AppLock>(),
        )
        .unwrap();
        assert_eq!(snapshot().unwrap_err()["kind"], "authorization");
        assert_eq!(
            fixture
                .invoke("set_group_file_sharing_override", body.clone())
                .unwrap_err()["kind"],
            "authorization"
        );
        assert!(handle.group_file_sharing_status().paused);
        fixture.app_state.app_lock().clear();
        let (entered, captured) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
        let lifecycle = fixture.node.0.blocking_write();
        let webview = fixture.webview.clone();
        let pending =
            std::thread::spawn(move || invoke(&webview, "set_group_file_sharing_override", body));
        captured
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        fixture
            .app_state
            .session()
            .set("replacement".into(), user("alice"), "pw".into());
        drop(lifecycle);
        assert_eq!(
            pending.join().unwrap().unwrap_err()["kind"],
            "authorization"
        );
        assert!(handle.group_file_sharing_status().paused);
    }

    #[test]
    fn registered_account_controls_reject_generic_writes_and_removals() {
        let fixture = Fixture::new();
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        for kind in [
            "dm_reaction",
            "dm_recall",
            "channel_custody",
            "group_inventory",
            "device_hostname",
        ] {
            let mut key = serde_json::json!({"kind":kind,"peer_account":"11".repeat(16),"target":"22".repeat(32),"actor_account":account});
            if kind == "dm_reaction" {
                key["emoji"] = serde_json::json!("👍");
            }
            if kind == "channel_custody" {
                key = serde_json::json!({"kind": kind, "channel": "22".repeat(32), "event": "33".repeat(32), "holder": "44".repeat(16)});
            }
            if kind == "group_inventory" {
                key = serde_json::json!({"kind":kind,"channel":"22".repeat(32),"source_device":"44".repeat(16)});
            }
            if kind == "device_hostname" {
                key = serde_json::json!({"kind":kind,"device_id":"44".repeat(16)});
            }
            for command in ["put_account_document", "remove_account_document"] {
                let result = fixture.invoke(command,serde_json::json!({"owner":"alice","expectedAccount":account,"key":key,"payloadBase64":"e30=","expected":null}));
                assert_eq!(
                    result.unwrap_err()["kind"],
                    "authorization",
                    "generic IPC must not forge a control: {command} {kind}"
                );
            }
            assert!(
                fixture
                    .invoke(
                        "get_account_document_meta",
                        serde_json::json!({"owner":"alice","expectedAccount":account,"key":key})
                    )
                    .unwrap()
                    .is_null()
            );
        }
    }

    #[test]
    fn registered_account_control_source_import_checks_account_and_queued_session() {
        let fixture = Fixture::new();
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        assert_eq!(
            fixture
                .invoke(
                    "publish_legacy_account_controls",
                    serde_json::json!({"owner":"alice","expectedAccount":"11".repeat(16)})
                )
                .unwrap_err()["kind"],
            "authorization"
        );
        let body = serde_json::json!({"owner":"alice","expectedAccount":account});
        fixture
            .invoke("publish_legacy_account_controls", body.clone())
            .unwrap();
        let (entered, captured) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
        let lifecycle = fixture.node.0.blocking_write();
        let webview = fixture.webview.clone();
        let pending =
            std::thread::spawn(move || invoke(&webview, "publish_legacy_account_controls", body));
        captured
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        fixture
            .app_state
            .session()
            .set("replacement".into(), user("alice"), "pw".into());
        drop(lifecycle);
        assert_eq!(
            pending.join().unwrap().unwrap_err()["kind"],
            "authorization"
        );
        *fixture.app_state.owner_command_captured.lock().unwrap() = None;
    }

    #[test]
    fn registered_public_avatar_rejects_originating_wrong_account() {
        let fixture = Fixture::new();
        let result = fixture.invoke(
            "publish_avatar",
            serde_json::json!({"owner":"alice","expectedAccount":"22".repeat(16),"avatar":null}),
        );
        assert!(
            result.is_err(),
            "a former account image must never be published under the replacement root"
        );
    }

    #[test]
    fn registered_public_avatar_rejects_queued_same_owner_account_replacement() {
        let fixture = Fixture::new();
        let replacement = Fixture::new();
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let replacement_account = replacement
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        assert_ne!(account, replacement_account);
        let (entered, captured) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
        let mut lifecycle = fixture.node.0.blocking_write();
        let webview = fixture.webview.clone();
        let pending = std::thread::spawn(move || {
            invoke(
                &webview,
                "publish_avatar",
                serde_json::json!({"owner":"alice","expectedAccount":account,"avatar":null}),
            )
        });
        captured
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let old = std::mem::replace(&mut *lifecycle, replacement.node.0.blocking_write().take());
        drop(lifecycle);
        assert!(
            pending.join().unwrap().is_err(),
            "queued old-root image cannot publish into replacement account with the same local owner"
        );
        *fixture.app_state.owner_command_captured.lock().unwrap() = None;
        tauri::async_runtime::block_on(async {
            old.unwrap().stop().await;
        });
    }

    #[test]
    fn registered_shared_drafts_reject_wrong_account_writer_and_queued_session() {
        let fixture = Fixture::new();
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let load = serde_json::json!({"owner":"alice","expectedAccount":account});
        let snapshot = fixture
            .invoke("load_conversation_drafts", load.clone())
            .unwrap();
        let conversation = format!("account:{}", "11".repeat(16));
        let mut changes = serde_json::Map::new();
        changes.insert(
            conversation.clone(),
            serde_json::json!({"text":"unfinished shared draft","protection":null,"expected":null}),
        );
        let body = serde_json::json!({"owner":"alice","expectedAccount":account,"session":snapshot["session"],"drafts":{},"protections":{},"changes":changes});
        let saved = fixture
            .invoke("save_conversation_drafts", body.clone())
            .unwrap();
        assert_eq!(saved["drafts"][&conversation], "unfinished shared draft");
        let mut wrong = load;
        wrong["expectedAccount"] = serde_json::json!("22".repeat(16));
        assert_eq!(
            fixture
                .invoke("load_conversation_drafts", wrong)
                .unwrap_err()["kind"],
            "authorization"
        );
        let mut stale = body.clone();
        stale["session"] = serde_json::json!("retired-writer");
        assert!(fixture.invoke("save_conversation_drafts", stale).is_err());
        let (entered, captured) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
        let lifecycle = fixture.node.0.blocking_write();
        let webview = fixture.webview.clone();
        let pending =
            std::thread::spawn(move || invoke(&webview, "save_conversation_drafts", body));
        captured
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        fixture
            .app_state
            .session()
            .set("replacement".into(), user("alice"), "pw".into());
        drop(lifecycle);
        assert_eq!(
            pending.join().unwrap().unwrap_err()["kind"],
            "authorization"
        );
        *fixture.app_state.owner_command_captured.lock().unwrap() = None;
    }

    #[test]
    fn registered_avatar_overrides_keep_tombstones_and_refuse_other_account_writes() {
        let fixture = Fixture::new();
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let target = "11".repeat(16);
        let image = "data:image/png;base64,iVBORw0KGgo=";
        let legacy = fixture.root.path().join("accounts/alice/avatars.json");
        std::fs::write(
            &legacy,
            serde_json::to_vec(&serde_json::json!({"avatars":{target.clone():image}})).unwrap(),
        )
        .unwrap();
        assert!(
            fixture
                .invoke(
                    "get_avatars",
                    serde_json::json!({"owner":"alice","expectedAccount":account})
                )
                .unwrap()
                .get(&target)
                .is_none(),
            "unbound legacy photos cannot be attributed by a one-device registry"
        );
        assert!(
            fixture
                .invoke("get_avatars", serde_json::json!({"owner":"alice"}))
                .unwrap()
                .get(&target)
                .is_none(),
            "bootstrap cannot expose another account's legacy photos"
        );
        let set = serde_json::json!({"owner":"alice","expectedAccount":account,"id":target,"dataUrl":image});
        fixture.invoke("set_avatar", set.clone()).unwrap();
        let get = serde_json::json!({"owner":"alice","expectedAccount":account});
        assert_eq!(
            fixture.invoke("get_avatars", get.clone()).unwrap()[&target],
            image
        );
        let mut wrong = set.clone();
        wrong["expectedAccount"] = serde_json::json!("22".repeat(16));
        assert_eq!(
            fixture.invoke("set_avatar", wrong).unwrap_err()["kind"],
            "authorization"
        );
        let mut clear = set;
        clear["dataUrl"] = serde_json::Value::Null;
        fixture.invoke("set_avatar", clear).unwrap();
        assert!(
            fixture
                .invoke("get_avatars", get.clone())
                .unwrap()
                .get(&target)
                .is_none()
        );
        let legacy = fixture.root.path().join("accounts/alice/avatars.json");
        std::fs::write(
            &legacy,
            serde_json::to_vec(&serde_json::json!({"avatars":{target.clone():image}})).unwrap(),
        )
        .unwrap();
        fixture
            .invoke("publish_legacy_avatar_overrides", get.clone())
            .unwrap();
        assert!(
            fixture
                .invoke("get_avatars", get)
                .unwrap()
                .get(&target)
                .is_none(),
            "source seeding must not resurrect a deleted picture"
        );
    }

    #[test]
    fn registered_message_favorites_validate_owner_and_reject_queued_session_changes() {
        use tauri::Manager;
        let fixture = Fixture::new();
        for (command, body) in message_favorite_command_cases("bob") {
            assert_eq!(
                fixture.invoke(command, body).unwrap_err()["kind"],
                "authorization"
            );
        }
        for change in ["relogin", "logout", "lock"] {
            for (command, body) in message_favorite_command_cases("alice") {
                fixture.app_state.app_lock().clear();
                fixture
                    .app_state
                    .session()
                    .set("entry".into(), user("alice"), "pw".into());
                let (entered, captured) = std::sync::mpsc::channel();
                *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
                let lifecycle = fixture.node.0.blocking_write();
                let webview = fixture.webview.clone();
                let pending = std::thread::spawn(move || invoke(&webview, command, body));
                let captured = captured.recv_timeout(std::time::Duration::from_secs(2));
                match change {
                    "logout" => fixture.app_state.session().clear(),
                    "relogin" => fixture.app_state.session().set(
                        "replacement".into(),
                        user("alice"),
                        "pw".into(),
                    ),
                    _ => crate::app_lock::lock_app(
                        fixture.webview.state::<AppState>(),
                        fixture.webview.state::<crate::app_lock::AppLock>(),
                    )
                    .unwrap(),
                }
                drop(lifecycle);
                let result = pending.join().unwrap();
                assert!(captured.is_ok(), "{command} captures entry before waiting");
                assert_eq!(
                    result.unwrap_err()["kind"],
                    "authorization",
                    "{command}: {change}"
                );
                *fixture.app_state.owner_command_captured.lock().unwrap() = None;
            }
        }
    }

    #[test]
    fn registered_lan_review_preview_denies_the_wrong_owner_and_a_locked_desktop() {
        use tauri::Manager;

        let fixture = Fixture::new();
        let target = fixture.offline_peer();
        let sent = fixture
            .invoke(
                "owner_enqueue_text",
                serde_json::json!({
                    "owner": "alice",
                    "account": target,
                    "text": "<tag>ordinary text</tag>",
                    "replyTo": null
                }),
            )
            .unwrap();
        let mut request = serde_json::json!({
            "owner": "alice",
            "source": {"kind": "account", "target": target, "message_ids": [sent]}
        });
        assert_eq!(
            fixture
                .invoke("owner_preview_lan_review", request.clone())
                .unwrap(),
            serde_json::json!("<tag>ordinary text</tag>")
        );
        request["owner"] = serde_json::json!("bob");
        assert_eq!(
            fixture
                .invoke("owner_preview_lan_review", request.clone())
                .unwrap_err()["kind"],
            "authorization"
        );

        request["owner"] = serde_json::json!("alice");
        let handle = fixture.webview.app_handle();
        crate::app_lock::lock_app(handle.state(), handle.state()).unwrap();
        assert_eq!(
            fixture
                .invoke("owner_preview_lan_review", request)
                .unwrap_err()["kind"],
            "authorization"
        );
    }

    #[test]
    #[ignore = "binds a physical LAN interface for native acceptance"]
    fn registered_lan_review_revokes_during_an_admitted_projection() {
        use std::io::{Read, Write};
        use std::net::{SocketAddr, TcpStream};
        use std::time::{Duration, Instant};

        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let text = "LAN review projection fixture";
        let id = fixture
            .invoke(
                "owner_enqueue_text",
                serde_json::json!({"owner":"alice","account":account,"text":text,"replyTo":null}),
            )
            .unwrap();
        let start = serde_json::json!({
            "owner": "alice",
            "source": {"kind": "account", "target": account, "message_ids": [id]},
            "preview": text
        });
        let grant = fixture
            .invoke("owner_start_lan_review", start.clone())
            .unwrap();
        let request = |grant: &serde_json::Value| {
            let url = grant["url"].as_str().unwrap();
            let (host, path) = url
                .strip_prefix("http://")
                .unwrap()
                .split_once('/')
                .unwrap();
            let address: SocketAddr = host.parse().unwrap();
            let mut socket = TcpStream::connect(address).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            write!(socket, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
            (socket, address)
        };
        let (entered, release) = fixture.app_state.lan_review.hold_next_projection();
        let (mut client, address) = request(&grant);
        entered.recv_timeout(Duration::from_secs(2)).unwrap();

        fixture
            .invoke(
                "owner_revoke_lan_review",
                serde_json::json!({"owner":"alice","grantId":grant["id"]}),
            )
            .unwrap();
        let mut body = Vec::new();
        if let Err(error) = client.read_to_end(&mut body) {
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        }
        assert!(body.is_empty());
        assert!(TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_err());
        assert!(
            fixture
                .invoke("owner_start_lan_review", start.clone())
                .is_err()
        );

        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let fresh = loop {
            if let Ok(grant) = fixture.invoke("owner_start_lan_review", start.clone()) {
                break grant;
            }
            assert!(
                Instant::now() < deadline,
                "worker did not release the reservation"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_ne!(fresh["id"], grant["id"]);
        let (entered, release) = fixture.app_state.lan_review.hold_next_projection();
        let (mut client, address) = request(&fresh);
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        fixture
            .invoke(
                "recall_message",
                serde_json::json!({"convId":account,"target":id,"isChannel":false}),
            )
            .unwrap();
        release.send(()).unwrap();
        let mut response = Vec::new();
        if let Err(error) = client.read_to_end(&mut response) {
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        }
        assert!(!response.starts_with(b"HTTP/1.1 200"));
        assert!(!String::from_utf8_lossy(&response).contains(text));
        let deadline = Instant::now() + Duration::from_secs(3);
        while TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() {
            assert!(
                Instant::now() < deadline,
                "recall did not retire the listener"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
            + 1_500;
        let expiring_id = fixture.invoke("owner_enqueue_text", serde_json::json!({
            "owner":"alice","account":account,"text":text,"replyTo":null,"expiresAtMs":expires,
        })).unwrap();
        let expiring = fixture
            .invoke(
                "owner_start_lan_review",
                serde_json::json!({
                    "owner":"alice",
                    "source":{"kind":"account","target":account,"message_ids":[expiring_id]},
                    "preview":text,
                }),
            )
            .unwrap();
        let (entered, release) = fixture.app_state.lan_review.hold_next_projection();
        let (mut client, _) = request(&expiring);
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut response = Vec::new();
        if let Err(error) = client.read_to_end(&mut response) {
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        }
        release.send(()).unwrap();
        assert!(
            response.is_empty(),
            "expiry closes the stalled request before disclosure"
        );

        let fresh_id = fixture
            .invoke(
                "owner_enqueue_text",
                serde_json::json!({
                    "owner":"alice","account":account,"text":text,"replyTo":null,
                }),
            )
            .unwrap();
        let fresh_start = serde_json::json!({
            "owner":"alice",
            "source":{"kind":"account","target":account,"message_ids":[fresh_id]},
            "preview":text,
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let fresh = loop {
            if let Ok(grant) = fixture.invoke("owner_start_lan_review", fresh_start.clone()) {
                break grant;
            }
            assert!(Instant::now() < deadline, "expired worker did not drain");
            std::thread::sleep(Duration::from_millis(20));
        };
        let (entered, release_projection) = fixture.app_state.lan_review.hold_next_projection();
        let (mut client, _) = request(&fresh);
        entered.recv_timeout(Duration::from_secs(2)).unwrap();

        let hold_session = || {
            let session = fixture.app_state.session().clone();
            let lease = session.capture().unwrap();
            let (entered, matching) = std::sync::mpsc::channel();
            let (release_session, resume) = std::sync::mpsc::channel();
            let authority = std::thread::spawn(move || {
                session
                    .matching(&lease, |_| {
                        entered.send(()).unwrap();
                        resume.recv_timeout(Duration::from_secs(5)).unwrap();
                    })
                    .unwrap();
            });
            matching.recv_timeout(Duration::from_secs(1)).unwrap();
            (release_session, authority)
        };
        let (release_session, authority) = hold_session();
        release_projection.send(()).unwrap();
        let mut response = Vec::new();
        if let Err(error) = client.read_to_end(&mut response) {
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        }
        assert!(
            response.is_empty(),
            "HTTP timeout must not wait for the desktop session mutex"
        );
        release_session.send(()).unwrap();
        authority.join().unwrap();

        // Releasing desktop authority does not join the earlier projection or
        // quiesce other source users. A read can fail closed while they drain.
        let recovery_deadline = Instant::now() + Duration::from_secs(3);
        let expected = loop {
            let (mut control, _) = request(&fresh);
            let mut response = String::new();
            control.read_to_string(&mut response).unwrap();
            if response.starts_with("HTTP/1.1 200") {
                break response;
            }
            assert!(
                response.starts_with("HTTP/1.1 404")
                    && response
                        .split_once("\r\n\r\n")
                        .is_some_and(|(_, body)| body.is_empty())
                    && Instant::now() < recovery_deadline,
                "control response status: {:?}",
                response.lines().next()
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(expected.ends_with(text));

        // A request that expires before it can acquire desktop authority
        // must not begin source projection after that authority unblocks.
        let (projected, release_projection) = fixture.app_state.lan_review.hold_next_projection();
        let (release_session, authority) = hold_session();
        let (mut client, _) = request(&fresh);
        let mut response = Vec::new();
        if let Err(error) = client.read_to_end(&mut response) {
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        }
        assert!(response.is_empty());
        release_session.send(()).unwrap();
        authority.join().unwrap();
        assert!(projected.recv_timeout(Duration::from_millis(300)).is_err());
        drop(release_projection);

        fixture
            .invoke(
                "owner_revoke_lan_review",
                serde_json::json!({
                    "owner":"alice","grantId":fresh["id"],
                }),
            )
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let fresh = loop {
            if let Ok(grant) = fixture.invoke("owner_start_lan_review", fresh_start.clone()) {
                break grant;
            }
            assert!(Instant::now() < deadline, "revoked response did not drain");
            std::thread::sleep(Duration::from_millis(20));
        };
        let (entered, release) = fixture.app_state.lan_review.hold_next_projection();
        let (mut client, address) = request(&fresh);
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        // Drop without running the graceful host-task drain.
        drop(fixture.node.0.blocking_write().take().unwrap());
        let mut response = Vec::new();
        if let Err(error) = client.read_to_end(&mut response) {
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        }
        assert!(response.is_empty());
        assert!(TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_err());
        assert!(fixture.app_state.lan_review.has_reservation());
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while fixture.app_state.lan_review.has_reservation() {
            assert!(
                Instant::now() < deadline,
                "aborted task abandoned its reservation"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    #[ignore = "binds a physical LAN interface for native acceptance"]
    fn registered_lan_review_withdraws_a_stalled_start_without_losing_work_ownership() {
        use std::time::{Duration, Instant};

        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let text = "LAN review startup fixture";
        let id = fixture
            .invoke(
                "owner_enqueue_text",
                serde_json::json!({"owner":"alice","account":account,"text":text,"replyTo":null}),
            )
            .unwrap();
        let start = serde_json::json!({
            "owner": "alice",
            "source": {"kind": "account", "target": account, "message_ids": [id]},
            "preview": text
        });
        // Warm the exact source so derived indexing does not affect this race.
        fixture
            .invoke("owner_preview_lan_review", start.clone())
            .unwrap();
        let (entered, release_preview) = fixture.app_state.lan_review.hold_next_projection();
        let webview = fixture.webview.clone();
        let request = start.clone();
        let preview =
            std::thread::spawn(move || invoke(&webview, "owner_preview_lan_review", request));
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            preview.join().unwrap().is_err(),
            "preview caller must time out"
        );
        assert!(
            fixture
                .invoke("owner_preview_lan_review", start.clone())
                .is_err(),
            "the actual blocked worker must retain the only preview slot"
        );
        release_preview.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(value) = fixture.invoke("owner_preview_lan_review", start.clone()) {
                assert_eq!(value, serde_json::json!(text));
                break;
            }
            assert!(
                Instant::now() < deadline,
                "preview worker did not release its slot"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        let (entered, release) = fixture.app_state.lan_review.hold_next_projection();
        let webview = fixture.webview.clone();
        let request = start.clone();
        let scheduled =
            std::thread::spawn(move || invoke(&webview, "owner_start_lan_review", request));
        entered.recv_timeout(Duration::from_secs(2)).unwrap();

        fixture
            .invoke(
                "owner_revoke_lan_review",
                serde_json::json!({"owner":"alice"}),
            )
            .unwrap();
        assert!(scheduled.join().unwrap().is_err());
        assert!(
            fixture
                .invoke("owner_start_lan_review", start.clone())
                .is_err()
        );

        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let fresh = loop {
            if let Ok(grant) = fixture.invoke("owner_start_lan_review", start.clone()) {
                break grant;
            }
            assert!(
                Instant::now() < deadline,
                "withdrawn startup retained the slot"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        fixture
            .invoke(
                "owner_revoke_lan_review",
                serde_json::json!({"owner":"alice","grantId":fresh["id"]}),
            )
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while fixture.app_state.lan_review.has_reservation() {
            assert!(Instant::now() < deadline, "revoked startup did not drain");
            std::thread::sleep(Duration::from_millis(20));
        }
        let (observing, release) = fixture.app_state.lan_review.hold_next_interface_scan();
        let webview = fixture.webview.clone();
        let scheduled =
            std::thread::spawn(move || invoke(&webview, "owner_start_lan_review", start));
        observing.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(fixture.node.0.blocking_write().take().unwrap());
        release.send(()).unwrap();
        assert!(scheduled.join().unwrap().is_err());
    }

    #[test]
    fn registered_message_favorites_save_search_edit_remove_and_keep_original() {
        let fixture = Fixture::new();
        let target = fixture.offline_peer();
        let sent = fixture.invoke("owner_enqueue_text", serde_json::json!({"owner":"alice","account":target,"text":"useful original","replyTo":null})).unwrap();
        let item = fixture.invoke("owner_save_message_favorite", serde_json::json!({"owner":"alice","source":{"kind":"account","target":target,"message_ids":[sent]},"metadata":{"title":"Runbook","description":"deployment steps","notes":{}}})).unwrap();
        let list = fixture
            .invoke(
                "owner_list_message_favorites",
                serde_json::json!({"owner":"alice","query":"deployment","offset":0,"limit":20}),
            )
            .unwrap();
        assert_eq!(list["items"][0]["id"], item["id"]);
        let edited = fixture.invoke("owner_edit_message_favorite", serde_json::json!({"owner":"alice","id":item["id"],"expectedRevision":item["revision"],"expectedDeviceId":item["device_id"],"metadata":{"title":"Updated","description":"new note","notes":{}}})).unwrap();
        assert!(fixture.invoke("owner_remove_message_favorite", serde_json::json!({"owner":"alice","id":item["id"],"expectedRevision":item["revision"],"expectedDeviceId":item["device_id"]})).is_err());
        fixture.invoke("owner_remove_message_favorite", serde_json::json!({"owner":"alice","id":edited["id"],"expectedRevision":edited["revision"],"expectedDeviceId":edited["device_id"]})).unwrap();
        let list = fixture
            .invoke(
                "owner_list_message_favorites",
                serde_json::json!({"owner":"alice","query":"","offset":0,"limit":20}),
            )
            .unwrap();
        assert_eq!(list["items"], serde_json::json!([]));
        let history = fixture
            .invoke(
                "owner_account_history",
                serde_json::json!({"owner":"alice","account":target,"limit":20}),
            )
            .unwrap();
        assert_eq!(history[0]["text"], "useful original");
    }

    #[test]
    fn registered_dm_repair_checks_owner_and_device_before_waking_delivery() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        for (owner, device, ok) in [
            ("alice", "invalid", false),
            ("other", &"1".repeat(32), false),
            ("alice", &"1".repeat(32), true),
        ] {
            assert_eq!(
                fixture
                    .invoke(
                        "owner_request_dm_repair",
                        serde_json::json!({"owner":owner,"account":account,"device":device})
                    )
                    .is_ok(),
                ok
            );
        }
    }

    #[test]
    fn registered_plain_file_selection_stages_the_explicit_payload_mode() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let source = fixture.root.path().join("plain.bin");
        let payload = b"one explicitly unencrypted attachment";
        std::fs::write(&source, payload).unwrap();
        let size = 64 * 1024 * 1024 + 1;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .unwrap()
            .set_len(size)
            .unwrap();
        let mut args = serde_json::json!({
            "owner": "alice",
            "account": account,
            "path": source,
            "media": false,
            "transferMode": "plainTcp"
        });
        args["protection"] = "authenticate".into();
        assert!(fixture.invoke("owner_enqueue_file", args.clone()).is_err());
        args.as_object_mut().unwrap().remove("protection");
        let now_ms = || {
            u64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis(),
            )
            .unwrap()
        };
        let before = now_ms();
        let accepted = fixture.invoke("owner_enqueue_file", args).unwrap();
        let after = now_ms();
        let file = accepted["fileConv"].as_str().unwrap();
        let snapshot = fixture
            .root
            .path()
            .join("accounts/alice/profile.direct-files")
            .join(format!("source-{file}"));
        // Plain TCP stages a randomized layout with padding and range proofs.
        // The core layout tests verify reconstruction of the original payload.
        assert!(std::fs::metadata(snapshot).unwrap().len() > size);

        let statuses = fixture
            .invoke("file_statuses", serde_json::json!({"fileConvs":[file]}))
            .unwrap();
        let status = &statuses[0];
        assert_eq!(status["transfer_mode"], "plainTcp");
        assert_eq!(status["custody_confirmed"], false);
        assert_eq!(status["short_custody_elapsed"], false);
        let retention = 3 * 24 * 60 * 60 * 1000;
        let deadline = status["short_custody_deadline_ms"].as_u64().unwrap();
        assert!((before + retention..=after + retention).contains(&deadline));
    }

    #[test]
    fn registered_manual_exports_record_explicit_and_derived_destinations() {
        // A child owns the configured native data root for the full IPC flow.
        // Other host tests can run concurrently without changing that root.
        const CHILD: &str = "MESH_TALK_TEST_MANUAL_PROJECTION_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "owner_commands::tests::registered_manual_exports_record_explicit_and_derived_destinations", "--nocapture"])
                .env(CHILD, "1").output().unwrap();
            assert!(
                result.status.success(),
                "{}{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        }
        let fixture = Fixture::new();
        crate::RUNTIME_DATA_ROOT
            .set(fixture.root.path().to_owned())
            .unwrap();
        let source = fixture.root.path().join("manual.bin");
        let payload = b"manual export evidence";
        std::fs::write(&source, payload).unwrap();
        let file = fixture
            .invoke(
                "owner_enqueue_file",
                serde_json::json!({
                    "owner":"alice","account":fixture.offline_peer(),"path":source,"media":false
                }),
            )
            .unwrap();
        let id = file["fileConv"].as_str().unwrap();
        let handle = tauri::async_runtime::block_on(fixture.node.node_handle()).unwrap();
        let receipt = || {
            handle
                .download_receipts("alice", &Default::default())
                .unwrap()
                .get(id)
                .cloned()
        };

        let explicit = fixture.root.path().join("chosen.bin");
        std::fs::write(&explicit, b"replace by request").unwrap();
        fixture
            .invoke(
                "save_file",
                serde_json::json!({"fileConv":id, "dest":explicit}),
            )
            .unwrap();
        assert_eq!(std::fs::read(&explicit).unwrap(), payload);
        assert_eq!(receipt().as_deref(), explicit.to_str());

        let directory = fixture.root.path().join("downloads");
        std::fs::create_dir(&directory).unwrap();
        let mut previous = explicit;
        for owner in [Some("alice"), None] {
            let mut body = serde_json::json!({"fileConv":id,"dir":directory});
            if let Some(owner) = owner {
                body["expectedOwner"] = owner.into();
            }
            let saved = fixture.invoke("save_file_to_dir", body).unwrap();
            let saved = std::path::PathBuf::from(saved.as_str().unwrap());
            assert_eq!(saved.parent(), Some(directory.as_path()));
            assert_ne!(saved, previous);
            assert_eq!(std::fs::read(&saved).unwrap(), payload);
            assert_eq!(std::fs::read(&previous).unwrap(), payload);
            assert_eq!(receipt().as_deref(), saved.to_str());
            previous = saved;
        }

        // Fail only the transaction after publication. The previous receipt
        // survives and a fresh projection must discover the new destination.
        let db = rusqlite::Connection::open(fixture.root.path().join("accounts/alice/profile.db"))
            .unwrap();
        // Open the fixture's SQLCipher profile using its stored passphrase
        // format and the host dev dependency's fast-test KDF profile.
        db.execute_batch(
            "PRAGMA key='mesh-talk:profile-indexed-database:v1:pw';
                          PRAGMA cipher_compatibility=4; PRAGMA kdf_iter=1;",
        )
        .unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_manual_receipt BEFORE INSERT ON download_receipts
                          BEGIN SELECT RAISE(ABORT,'injected receipt failure'); END;",
        )
        .unwrap();
        let interrupted = fixture.root.path().join("interrupted.bin");
        assert!(
            fixture
                .invoke(
                    "save_file",
                    serde_json::json!({"fileConv":id,"dest":interrupted})
                )
                .is_err()
        );
        assert_eq!(std::fs::read(&interrupted).unwrap(), payload);
        assert_eq!(receipt().as_deref(), previous.to_str());
        db.execute_batch("DROP TRIGGER reject_manual_receipt")
            .unwrap();

        let open = |change| {
            fixture
                .invoke(
                    "download_projection",
                    serde_json::json!({"owner":"alice","change":change}),
                )
                .unwrap()
        };
        let missing = open(serde_json::json!({"kind":"open"}));
        assert_eq!(missing["missing"], true);
        let restored = open(
            serde_json::json!({"kind":"open","scope":missing["scope"],"legacy":{"paths":{(id):previous},"queue":[]}}),
        );
        assert_eq!(restored["paths"][id], serde_json::json!(interrupted));
        assert_eq!(receipt().as_deref(), interrupted.to_str());

        // Original locations never replace the export receipt or disclose the
        // path in a profile-open response. Resolve it only on user activation.
        let original_root = tempfile::tempdir().unwrap();
        let original = original_root.path().join("manual.bin");
        std::fs::write(&original, payload).unwrap();
        let lookup = serde_json::json!({"kind":"original","scope":missing["scope"],"id":id});
        let mut register = lookup.clone();
        register["path"] = serde_json::json!(original);
        assert_eq!(open(register.clone()), serde_json::json!([id]));
        assert_eq!(open(lookup.clone()), serde_json::json!(original));
        let reopened = open(serde_json::json!({"kind":"open"}));
        assert_eq!(reopened["originals"], serde_json::json!([id]));
        assert_eq!(reopened["paths"], restored["paths"]);
        assert!(
            !reopened
                .to_string()
                .contains(&serde_json::json!(original).to_string())
        );
        register["path"] = serde_json::json!(source);
        assert!(open(register).is_null());
        assert!(
            fixture
                .invoke(
                    "download_projection",
                    serde_json::json!({
                        "owner":"alice","change":{"kind":"original","id":id,"scope":"other-device"}
                    })
                )
                .is_err()
        );
        std::fs::remove_file(&original).unwrap();
        assert!(open(lookup).is_null());

        std::fs::write(&interrupted, b"user edit after restore").unwrap();
        let again = open(serde_json::json!({"kind":"open"}));
        assert_eq!(again["paths"], restored["paths"]);
        assert_eq!(
            std::fs::read(&interrupted).unwrap(),
            b"user edit after restore"
        );
        let mut check = serde_json::json!({"kind":"check_saved","scope":missing["scope"],"id":id,"expected":interrupted,"recover":false});
        assert_eq!(open(check.clone()), "present");
        std::fs::remove_file(&interrupted).unwrap();
        assert_eq!(open(check.clone()), "missing");
        assert_eq!(receipt().as_deref(), interrupted.to_str());
        check["recover"] = true.into();
        let mut stale = check.clone();
        stale["expected"] = serde_json::json!(previous);
        assert_eq!(open(stale), "changed");
        assert_eq!(open(check.clone()), "retired");
        assert_eq!(open(check), "changed");
        assert!(receipt().is_none());
        assert!(
            open(serde_json::json!({"kind":"open"}))["paths"]
                .get(id)
                .is_none()
        );
    }

    #[test]
    fn registered_message_favorite_files_retain_export_and_revoke_access() {
        use tauri::Manager;

        let fixture = Fixture::new();
        let target = fixture.offline_peer();
        let bytes = b"retained attachment\0\xff\n";
        let source_path = fixture.root.path().join("attachment.bin");
        std::fs::write(&source_path, bytes).unwrap();
        let file = fixture
            .invoke(
                "owner_enqueue_file",
                serde_json::json!({"owner":"alice","account":target,"path":source_path,"media":false}),
            )
            .unwrap();
        let file_conv = &file["fileConv"];
        let available = serde_json::json!({"owner":"alice","fileConv":file_conv});
        let export_path = fixture.root.path().join("export.bin");
        let export = serde_json::json!({"owner":"alice","fileConv":file_conv,"dest":export_path,"toDirectory":false});

        // Ordinary attachment availability alone never authorizes Favorites IPC.
        assert_eq!(
            fixture
                .invoke("owner_favorite_file_available", available.clone())
                .unwrap(),
            false
        );
        assert!(
            fixture
                .invoke("owner_read_favorite_file", available.clone())
                .is_err()
        );
        assert!(
            fixture
                .invoke("owner_save_favorite_file", export.clone())
                .is_err()
        );
        assert!(!export_path.exists());
        let handle = tauri::async_runtime::block_on(fixture.node.node_handle()).unwrap();
        assert!(
            handle
                .download_receipts("alice", &Default::default())
                .unwrap()
                .is_empty()
        );

        let favorite = fixture.invoke("owner_save_message_favorite", serde_json::json!({"owner":"alice","source":{"kind":"account","target":target,"message_ids":[file["id"]]},"metadata":{"title":"Attachment","description":"","notes":{}}})).unwrap();
        std::fs::remove_file(&source_path).unwrap();
        fixture
            .invoke(
                "clear_conversation",
                serde_json::json!({"convId":target,"isChannel":false}),
            )
            .unwrap();
        assert_eq!(
            fixture
                .invoke(
                    "owner_account_history",
                    serde_json::json!({"owner":"alice","account":target,"limit":20})
                )
                .unwrap(),
            serde_json::json!([])
        );
        assert_eq!(
            fixture
                .invoke("owner_favorite_file_available", available.clone())
                .unwrap(),
            true
        );
        assert_eq!(
            fixture
                .invoke("owner_favorite_file_status", available.clone())
                .unwrap(),
            "retained"
        );
        let summary = fixture
            .invoke(
                "owner_favorite_storage",
                serde_json::json!({"owner":"alice"}),
            )
            .unwrap();
        assert_eq!(summary["bytes"], bytes.len());
        assert_eq!(summary["files"][0]["file_conv"], *file_conv);
        assert!(
            fixture
                .invoke(
                    "owner_set_favorite_budget",
                    serde_json::json!({"owner":"bob","budgetBytes":1})
                )
                .is_err()
        );
        fixture
            .invoke(
                "owner_set_favorite_budget",
                serde_json::json!({"owner":"alice","budgetBytes":1}),
            )
            .unwrap();
        assert_eq!(
            fixture
                .invoke(
                    "owner_favorite_storage",
                    serde_json::json!({"owner":"alice"})
                )
                .unwrap()["budget_bytes"],
            1
        );
        // The registered command's raw response is decoded as an array by invoke.
        assert_eq!(
            fixture
                .invoke("owner_read_favorite_file", available.clone())
                .unwrap(),
            serde_json::json!(bytes.as_slice())
        );
        assert_eq!(
            fixture
                .invoke("owner_save_favorite_file", export.clone())
                .unwrap(),
            serde_json::json!(export_path)
        );
        assert_eq!(std::fs::read(&export_path).unwrap(), bytes);

        let directory = fixture.root.path().join("downloads");
        std::fs::create_dir(&directory).unwrap();
        let existing = directory.join("attachment.bin");
        std::fs::write(&existing, b"keep existing download").unwrap();
        let saved = fixture.invoke("owner_save_favorite_file", serde_json::json!({"owner":"alice","fileConv":file_conv,"dest":directory,"toDirectory":true})).unwrap();
        let saved = std::path::PathBuf::from(saved.as_str().unwrap());
        assert_eq!(saved.parent(), Some(directory.as_path()));
        assert_ne!(saved, existing);
        assert_eq!(std::fs::read(&saved).unwrap(), bytes);
        assert_eq!(std::fs::read(&existing).unwrap(), b"keep existing download");
        // No renderer callback runs in this IPC fixture. The native reply already
        // has its selected destination recorded under the authenticated owner.
        let receipts = handle
            .download_receipts("alice", &Default::default())
            .unwrap();
        assert_eq!(
            receipts[file_conv.as_str().unwrap()],
            saved.to_str().unwrap()
        );
        assert!(
            handle
                .download_receipts("bob", &Default::default())
                .unwrap()
                .is_empty()
        );
        drop(handle);

        // Queue commands with real retained plaintext behind the runtime gate.
        // A replacement owner or app lock must prevent both disclosure and writes.
        for change in ["switch-owner", "lock"] {
            for command in [
                "owner_favorite_file_available",
                "owner_read_favorite_file",
                "owner_save_favorite_file",
            ] {
                fixture.app_state.app_lock().clear();
                fixture
                    .app_state
                    .session()
                    .set("entry".into(), user("alice"), "pw".into());
                let denied_path = fixture
                    .root
                    .path()
                    .join(format!("denied-{change}-{command}"));
                let body = serde_json::json!({"owner":"alice","fileConv":file_conv,"dest":denied_path,"toDirectory":false});
                let (entered, captured) = std::sync::mpsc::channel();
                *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
                let lifecycle = fixture.node.0.blocking_write();
                let webview = fixture.webview.clone();
                let pending = std::thread::spawn(move || invoke(&webview, command, body));
                let captured = captured.recv_timeout(std::time::Duration::from_secs(2));
                if change == "switch-owner" {
                    fixture
                        .app_state
                        .session()
                        .set("replacement".into(), user("bob"), "pw".into());
                } else {
                    crate::app_lock::lock_app(
                        fixture.webview.state::<AppState>(),
                        fixture.webview.state::<crate::app_lock::AppLock>(),
                    )
                    .unwrap();
                }
                drop(lifecycle);
                let result = pending.join().unwrap();
                *fixture.app_state.owner_command_captured.lock().unwrap() = None;
                assert!(captured.is_ok(), "{command} captures entry before waiting");
                assert_eq!(
                    result.unwrap_err()["kind"],
                    "authorization",
                    "{change}: {command}"
                );
                assert!(
                    !denied_path.exists(),
                    "{change}: {command} must not export bytes"
                );
            }
        }
        fixture.app_state.app_lock().clear();
        fixture
            .app_state
            .session()
            .set("restored".into(), user("alice"), "pw".into());
        assert_eq!(
            fixture
                .invoke("owner_read_favorite_file", available.clone())
                .unwrap(),
            serde_json::json!(bytes.as_slice())
        );

        fixture.invoke("owner_remove_message_favorite", serde_json::json!({"owner":"alice","id":favorite["id"],"expectedRevision":favorite["revision"],"expectedDeviceId":favorite["device_id"]})).unwrap();
        assert_eq!(
            fixture
                .invoke("owner_favorite_file_available", available.clone())
                .unwrap(),
            false
        );
        assert!(
            fixture
                .invoke("owner_read_favorite_file", available)
                .is_err()
        );
        // Denial must leave an existing explicit destination untouched too.
        std::fs::write(&export_path, b"keep destination").unwrap();
        assert!(fixture.invoke("owner_save_favorite_file", export).is_err());
        assert_eq!(std::fs::read(&export_path).unwrap(), b"keep destination");
        let denied_path = fixture.root.path().join("removed-export.bin");
        assert!(fixture.invoke("owner_save_favorite_file", serde_json::json!({"owner":"alice","fileConv":file_conv,"dest":denied_path,"toDirectory":false})).is_err());
        assert!(!denied_path.exists());
    }

    #[test]
    fn registered_reaction_summaries_are_selected_bounded_and_account_owned() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let id = fixture
            .invoke(
                "owner_enqueue_text",
                serde_json::json!({"owner":"alice","account":account,"text":"selected reaction"}),
            )
            .unwrap();
        fixture
            .invoke(
                "react_account",
                serde_json::json!({"account":account,"target":id,"emoji":"👍","remove":false}),
            )
            .unwrap();
        let mut request = serde_json::json!({"owner":"alice","kind":"account","target":account,"targets":[id],"cursor":null});
        let mut completed = None;
        for _ in 0..128 {
            let response = fixture
                .invoke("owner_reaction_summaries", request.clone())
                .unwrap();
            assert!(serde_json::to_vec(&response).unwrap().len() <= 1024 * 1024);
            if response["pending"] == false {
                completed = Some(response);
                break;
            }
            assert_eq!(response["items"], serde_json::json!([]));
            assert!(response["next"].is_string());
            request["cursor"] = response["next"].clone();
        }
        let response = completed.expect("finite selected reaction projection completes");
        assert_eq!(
            response["items"],
            serde_json::json!([{"target":id,"emoji":"👍","count":1,"from_me":true}])
        );
        assert_eq!(response["next"], serde_json::Value::Null);
        request["owner"] = serde_json::json!("bob");
        assert_eq!(
            fixture
                .invoke("owner_reaction_summaries", request.clone())
                .unwrap_err()["kind"],
            "authorization"
        );
        request["owner"] = serde_json::json!("alice");
        request["targets"] = serde_json::json!(vec![id; 65]);
        assert_eq!(
            fixture
                .invoke("owner_reaction_summaries", request)
                .unwrap_err()["kind"],
            "invalid-input"
        );
    }

    #[test]
    fn registered_search_validates_inputs_and_explicit_owner() {
        let fixture = Fixture::new();
        for kind in ["account", "channel", "legacy-device"] {
            let length = if kind == "channel" { 32 } else { 16 };
            for (target, message_id) in [
                ("gg".repeat(length), serde_json::json!("01".repeat(32))),
                ("01".repeat(length), serde_json::json!("aa")),
                ("a".into(), serde_json::Value::Null),
            ] {
                assert_eq!(fixture.invoke("owner_search_context", serde_json::json!({"owner":"alice","reference":{"kind":kind,"target":target,"message_id":message_id}})).unwrap_err()["kind"], "invalid-input");
            }
            assert_eq!(fixture.invoke("owner_search_context", serde_json::json!({"owner":"bob","reference":{"kind":kind,"target":"01".repeat(length),"message_id":null}})).unwrap_err()["kind"], "authorization");
        }
        assert_eq!(
            fixture
                .invoke(
                    "owner_search_recent",
                    serde_json::json!({"owner":"bob","query":"token"})
                )
                .unwrap_err()["kind"],
            "authorization"
        );
        assert_eq!(
            fixture
                .invoke(
                    "owner_search_recent",
                    serde_json::json!({"owner":"alice","query":"é".repeat(2049)})
                )
                .unwrap_err()["kind"],
            "invalid-input"
        );
        assert!(
            fixture
                .invoke(
                    "owner_search_recent",
                    serde_json::json!({"owner":"alice","query":"é".repeat(2048)})
                )
                .is_ok()
        );
        for reference in [
            serde_json::json!({"kind":"other","target":"01".repeat(16),"message_id":null}),
            serde_json::json!({"kind":"account","message_id":null}),
            serde_json::json!({"kind":"account","target":"01".repeat(16)}),
            serde_json::json!({"kind":"account","target":42,"message_id":null}),
            serde_json::json!({"kind":"account","target":"01".repeat(16),"message_id":42}),
            serde_json::json!(null),
        ] {
            assert_eq!(
                fixture
                    .invoke(
                        "owner_search_context",
                        serde_json::json!({"owner":"alice","reference":reference})
                    )
                    .unwrap_err()["kind"],
                "invalid-input"
            );
        }
    }

    #[test]
    fn registered_search_caps_hits_and_context_serialized_bytes() {
        let started = std::time::Instant::now();
        struct SearchFixtureFinished(std::time::Instant);
        impl Drop for SearchFixtureFinished {
            fn drop(&mut self) {
                eprintln!(
                    "search cap fixture phase=finished elapsed_ms={}",
                    self.0.elapsed().as_millis()
                );
            }
        }
        // Declared before Fixture so this observes its unchanged natural teardown.
        let _finished = SearchFixtureFinished(started);
        let phase = |phase: &str, corpus_rows: usize| {
            eprintln!(
                "search cap fixture phase={phase} corpus_rows={corpus_rows} elapsed_ms={}",
                started.elapsed().as_millis()
            );
        };
        phase("start", 0);
        let fixture = Fixture::new();
        phase("init", 0);
        let channel = fixture
            .invoke(
                "create_channel",
                serde_json::json!({"name":"Caps", "memberAccountIds":[]}),
            )
            .unwrap();
        phase("create", 0);
        fixture
            .invoke(
                "send_channel_message",
                serde_json::json!({"channelId":channel,"text":"cap token"}),
            )
            .unwrap();
        phase("registered_send", 1);
        fixture.seed_channel_search_corpus(&channel, "cap token", 200);
        phase("search1_begin", 201);
        let results = fixture
            .invoke(
                "owner_search_recent",
                serde_json::json!({"owner":"alice","query":"cap token"}),
            )
            .unwrap();
        phase("search1_returned", 201);
        assert_eq!(results["hits"].as_array().unwrap().len(), 200);
        assert_eq!(results["coverage"]["truncated"], true);
        let text = "oversize token ".to_owned() + &"x".repeat(60_000);
        phase("large_sends_begin", 201);
        fixture.seed_channel_search_corpus(&channel, &text, 20);
        phase("search2_begin", 221);
        let results = fixture
            .invoke(
                "owner_search_recent",
                serde_json::json!({"owner":"alice","query":"oversize token"}),
            )
            .unwrap();
        phase("search2_returned", 221);
        let reference = results["hits"][0]["reference"].clone();
        phase("context_begin", 221);
        let response = fixture
            .invoke(
                "owner_search_context",
                serde_json::json!({"owner":"alice","reference":reference}),
            )
            .unwrap();
        phase("context_returned", 221);
        assert_eq!(
            response,
            serde_json::json!({"status":"unavailable","reference":reference,"messages":[],"newer_entries":null})
        );
        phase("assert_complete", 221);
    }

    #[test]
    fn registered_search_recent_response_byte_cap_keeps_newest_prefix() {
        let fixture = Fixture::new();
        let channel = fixture
            .invoke(
                "create_channel",
                serde_json::json!({"name":"Bytes", "memberAccountIds":[]}),
            )
            .unwrap();
        let text = "byte cap token ".to_owned() + &"x".repeat(60_000);
        fixture.seed_channel_search_corpus(&channel, &text, 20);
        let results = fixture
            .invoke(
                "owner_search_recent",
                serde_json::json!({"owner":"alice","query":"byte cap token"}),
            )
            .unwrap();
        assert!(serde_json::to_vec(&results).unwrap().len() <= 1024 * 1024);
        assert_eq!(results["coverage"]["truncated"], true);
        let hits = results["hits"].as_array().unwrap();
        assert!(!hits.is_empty() && hits.len() < 20);
        let history = fixture
            .invoke(
                "channel_history",
                serde_json::json!({"channelId":channel,"limit":25}),
            )
            .unwrap();
        assert_eq!(
            hits.iter()
                .map(|hit| hit["reference"]["message_id"].clone())
                .collect::<Vec<_>>(),
            history
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .take(hits.len())
                .map(|entry| entry["id"].clone())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn registered_protected_click_reveal_redacts_history_and_rejects_plaintext() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let id = fixture.invoke("owner_enqueue_text", serde_json::json!({"owner":"alice","account":account,"text":"protected secret","protection":"click"})).unwrap();
        let reference = serde_json::json!({"kind":"account","target":account,"message_id":id});
        let history = fixture
            .invoke(
                "owner_account_history",
                serde_json::json!({"owner":"alice","account":account,"limit":50}),
            )
            .unwrap();
        assert!(!history.to_string().contains("protected secret"));
        assert_eq!(history[0]["protection"], "click");
        let revealed = fixture
            .invoke(
                "owner_reveal_message",
                serde_json::json!({"owner":"alice","reference":reference}),
            )
            .unwrap();
        assert_eq!(revealed["text"], "protected secret");
        assert_eq!(revealed["visible_for_ms"], 30_000);
        fixture
            .invoke(
                "recall_message",
                serde_json::json!({"convId":account,"target":id,"isChannel":false}),
            )
            .unwrap();
        assert!(
            fixture
                .invoke(
                    "owner_reveal_message",
                    serde_json::json!({"owner":"alice","reference":reference})
                )
                .is_err()
        );
        let recalled = fixture
            .invoke(
                "owner_account_history",
                serde_json::json!({"owner":"alice","account":account,"limit":50}),
            )
            .unwrap();
        assert!(!recalled.to_string().contains("protected secret"));
        let plain = fixture
            .invoke(
                "owner_enqueue_text",
                serde_json::json!({"owner":"alice","account":account,"text":"ordinary"}),
            )
            .unwrap();
        assert!(fixture.invoke("owner_reveal_message", serde_json::json!({"owner":"alice","reference":{"kind":"account","target":account,"message_id":plain}})).is_err());
    }

    #[test]
    fn protected_image_authentication_failure_and_lock_transition_never_return_bytes() {
        use tauri::Manager;
        for change in ["cancel", "lock-clear"] {
            let fixture = Fixture::new();
            let account = fixture.offline_peer();
            let path = fixture.root.path().join("authenticated.png");
            std::fs::write(&path, b"\x89PNG\r\n\x1a\nsecret").unwrap();
            let accepted = fixture.invoke("owner_enqueue_file", serde_json::json!({"owner":"alice","account":account,"path":path,"media":true,"protection":"authenticate"})).unwrap();
            let reference = mesh_talk_core::node::SearchReference::Account {
                account_id: account,
                message_id: Some(super::parse_id(accepted["id"].as_str().unwrap()).unwrap()),
            };
            let admission = crate::runtime_admission::RuntimeAdmission::capture(
                &fixture.app_state,
                &fixture.node,
                "alice",
            )
            .unwrap();
            let lock = fixture.app_state.app_lock().clone();
            let revision = lock.authorization_revision().unwrap();
            let result = tauri::async_runtime::block_on(super::search::reveal_image_with_verifier(
                admission,
                lock.clone(),
                revision,
                reference,
                || async {
                    if change == "cancel" {
                        return Err(crate::commands::CommandError::Authentication(
                            "canceled".into(),
                        ));
                    }
                    crate::app_lock::lock_app(
                        fixture.webview.state::<AppState>(),
                        fixture.webview.state::<crate::app_lock::AppLock>(),
                    )
                    .unwrap();
                    lock.clear();
                    Ok(())
                },
            ));
            assert!(result.is_err(), "{change} never returns image bytes");
        }
    }

    #[test]
    fn registered_protected_paste_retry_preserves_source_until_durable_acceptance() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let channel = fixture
            .invoke(
                "create_channel",
                serde_json::json!({"name":"Retry images","memberAccountIds":[]}),
            )
            .unwrap();
        for protection in [serde_json::Value::Null, serde_json::json!("click")] {
            for (command, key, valid, invalid) in [
                (
                    "owner_enqueue_file",
                    "account",
                    serde_json::json!(account),
                    serde_json::json!("ab".repeat(16)),
                ),
                (
                    "owner_enqueue_channel_file",
                    "channelId",
                    channel.clone(),
                    serde_json::json!("ab".repeat(32)),
                ),
            ] {
                let source = fixture.invoke("write_temp_file", serde_json::json!({"bytes":b"\x89PNG\r\n\x1a\nretry image".as_slice(),"ext":"png","name":"retry.png"})).unwrap();
                let path = std::path::PathBuf::from(source.as_str().unwrap());
                let mut body = serde_json::json!({"owner":"alice","path":source,"media":true,"protection":protection});
                body[key] = invalid;
                let mut retired = body.clone();
                retired["owner"] = serde_json::json!("retired");
                assert!(fixture.invoke(command, retired).is_err());
                assert!(
                    path.is_file(),
                    "{command} preserves source after owner rejection"
                );
                let mut malformed = body.clone();
                malformed[key] = serde_json::json!("malformed");
                assert!(fixture.invoke(command, malformed).is_err());
                assert!(
                    path.is_file(),
                    "{command} preserves source after malformed destination"
                );
                assert!(
                    fixture.invoke(command, body.clone()).is_err(),
                    "{command} rejects missing destination"
                );
                assert!(
                    path.is_file(),
                    "{command} preserves retry source after rejection"
                );
                body[key] = valid;
                let accepted = fixture.invoke(command, body).unwrap();
                assert_eq!(accepted["id"].as_str().unwrap().len(), 64);
                assert!(
                    !path.exists(),
                    "{command} removes staging source only after durable acceptance"
                );
            }
        }
    }

    #[test]
    fn registered_protected_image_reveal_requires_exact_authority_and_blocks_ordinary_reads() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let channel = fixture
            .invoke(
                "create_channel",
                serde_json::json!({"name":"Protected images","memberAccountIds":[]}),
            )
            .unwrap();
        let path = fixture.root.path().join("protected.png");
        let bytes = b"\x89PNG\r\n\x1a\nprotected image bytes";
        std::fs::write(&path, bytes).unwrap();
        for (kind, target, command, key) in [
            (
                "account",
                serde_json::json!(account),
                "owner_enqueue_file",
                "account",
            ),
            (
                "channel",
                channel,
                "owner_enqueue_channel_file",
                "channelId",
            ),
        ] {
            let mut body =
                serde_json::json!({"owner":"alice","path":path,"media":true,"protection":"click"});
            body[key] = target.clone();
            let accepted = fixture.invoke(command, body).unwrap();
            let reference =
                serde_json::json!({"kind":kind,"target":target,"message_id":accepted["id"]});
            let revealed = fixture
                .invoke(
                    "owner_reveal_image",
                    serde_json::json!({"owner":"alice","reference":reference}),
                )
                .unwrap();
            assert_eq!(revealed, serde_json::to_value(bytes.as_slice()).unwrap());
            assert!(
                fixture
                    .invoke(
                        "owner_reveal_message",
                        serde_json::json!({"owner":"alice","reference":reference})
                    )
                    .is_err()
            );
            for read in [
                "read_media",
                "read_media_preview",
                "read_file",
                "early_thumbnail",
                "open_video_reader",
            ] {
                assert!(
                    fixture
                        .invoke(read, serde_json::json!({"fileConv":accepted["fileConv"]}))
                        .is_err(),
                    "{kind}: {read}"
                );
            }
            assert_eq!(
                fixture
                    .invoke(
                        "owner_reveal_image",
                        serde_json::json!({"owner":"bob","reference":reference})
                    )
                    .unwrap_err()["kind"],
                "authorization"
            );
        }
        let ordinary_content = b"\x89PNG\r\n\x1a\nordinary image bytes";
        std::fs::write(&path, ordinary_content).unwrap();
        let ordinary = fixture
            .invoke(
                "owner_enqueue_file",
                serde_json::json!({"owner":"alice","account":account,"path":path,"media":true}),
            )
            .unwrap();
        assert!(fixture.invoke("owner_reveal_image", serde_json::json!({"owner":"alice","reference":{"kind":"account","target":account,"message_id":ordinary["id"]}})).is_err());
        let ordinary_bytes = fixture
            .invoke(
                "read_media",
                serde_json::json!({"fileConv":ordinary["fileConv"]}),
            )
            .unwrap();
        assert_eq!(
            ordinary_bytes,
            serde_json::to_value(ordinary_content.as_slice()).unwrap()
        );
    }

    #[test]
    fn registered_protected_channel_reveal_preserves_namespace_and_redacts_history() {
        let fixture = Fixture::new();
        let channel = fixture
            .invoke(
                "create_channel",
                serde_json::json!({"name":"Protected", "memberAccountIds":[]}),
            )
            .unwrap();
        let id = fixture.invoke("owner_enqueue_channel_text", serde_json::json!({"owner":"alice","channelId":channel,"text":"channel protected secret","protection":"click"})).unwrap();
        let history = fixture
            .invoke(
                "channel_history",
                serde_json::json!({"channelId":channel,"limit":10}),
            )
            .unwrap();
        assert!(!history.to_string().contains("channel protected secret"));
        assert_eq!(history[0]["protection"], "click");
        let revealed = fixture.invoke("owner_reveal_message", serde_json::json!({"owner":"alice","reference":{"kind":"channel","target":channel,"message_id":id}})).unwrap();
        assert_eq!(revealed["text"], "channel protected secret");
    }

    #[test]
    fn protected_authentication_rechecks_authority_runtime_and_retention() {
        use mesh_talk_core::node::SearchReference;
        use tauri::Manager;
        for change in [
            "success",
            "cancel",
            "lock",
            "lock-clear",
            "relogin",
            "recall",
            "replace-runtime",
            "expire",
        ] {
            let fixture = Fixture::new();
            let account = fixture.offline_peer();
            let expires = (change == "expire").then(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as u64
                    + 1500
            });
            let id = fixture.invoke("owner_enqueue_text", serde_json::json!({"owner":"alice","account":account,"text":"authenticated secret","protection":"authenticate","expiresAtMs":expires})).unwrap();
            let reference = SearchReference::Account {
                account_id: account.clone(),
                message_id: Some(super::parse_id(id.as_str().unwrap()).unwrap()),
            };
            let admission = crate::runtime_admission::RuntimeAdmission::capture(
                &fixture.app_state,
                &fixture.node,
                "alice",
            )
            .unwrap();
            let lock = fixture.app_state.app_lock().clone();
            let revision = lock.authorization_revision().unwrap();
            let replacement = (change == "replace-runtime").then(Fixture::new);
            let response =
                tauri::async_runtime::block_on(super::search::reveal_message_with_verifier(
                    admission,
                    lock.clone(),
                    revision,
                    reference,
                    || async {
                        match change {
                            "cancel" => {
                                return Err(crate::commands::CommandError::Authentication(
                                    "canceled".into(),
                                ));
                            }
                            "lock" | "lock-clear" => {
                                crate::app_lock::lock_app(
                                    fixture.webview.state::<AppState>(),
                                    fixture.webview.state::<crate::app_lock::AppLock>(),
                                )
                                .unwrap();
                                if change == "lock-clear" {
                                    lock.clear();
                                }
                            }
                            "relogin" => fixture.app_state.session().set(
                                "replacement".into(),
                                user("alice"),
                                "pw".into(),
                            ),
                            "recall" => {
                                let handle = fixture.node.0.read().await.as_ref().unwrap().handle();
                                handle
                                    .recall_account_if(
                                        &account,
                                        super::parse_id(id.as_str().unwrap()).unwrap(),
                                        |commit| commit(),
                                    )
                                    .await
                                    .unwrap();
                            }
                            "replace-runtime" => {
                                let new = replacement.as_ref().unwrap().node.0.write().await.take();
                                let old =
                                    std::mem::replace(&mut *fixture.node.0.write().await, new);
                                if let Some(old) = old {
                                    old.stop().await;
                                }
                            }
                            "expire" => {
                                tokio::time::sleep(std::time::Duration::from_millis(1600)).await
                            }
                            _ => {}
                        }
                        Ok(())
                    },
                ));
            if change == "success" {
                assert_eq!(
                    serde_json::to_value(response.unwrap()).unwrap()["text"],
                    "authenticated secret"
                );
                assert!(!lock.is_locked(), "revealing does not alter app lock");
            } else {
                assert!(response.is_err(), "{change} must never return plaintext");
            }
        }
    }

    #[test]
    fn registered_protected_reveal_requires_exact_reference_and_current_owner() {
        let fixture = Fixture::new();
        for command in ["owner_reveal_message", "owner_reveal_image"] {
            for reference in [
                serde_json::json!({"kind":"account","target":"01".repeat(16),"message_id":null}),
                serde_json::json!({"kind":"legacy-device","target":"01".repeat(16),"message_id":"01".repeat(32)}),
                serde_json::json!({"kind":"channel","target":"bad","message_id":"01".repeat(32)}),
            ] {
                assert_eq!(
                    fixture
                        .invoke(
                            command,
                            serde_json::json!({"owner":"alice","reference":reference})
                        )
                        .unwrap_err()["kind"],
                    "invalid-input"
                );
            }
            assert_eq!(fixture.invoke(command, serde_json::json!({"owner":"bob","reference":{"kind":"account","target":"01".repeat(16),"message_id":"01".repeat(32)}})).unwrap_err()["kind"], "authorization");
        }
    }

    #[test]
    fn registered_search_rejects_queued_replaced_owner_and_app_lock() {
        use tauri::Manager;
        let fixture = Fixture::new();
        for change in ["relogin", "logout", "lock"] {
            for (command, body) in [
                (
                    "owner_reaction_summaries",
                    serde_json::json!({"owner":"alice","kind":"account","target":"01".repeat(16),"targets":["01".repeat(32)],"cursor":null}),
                ),
                (
                    "owner_search_recent",
                    serde_json::json!({"owner":"alice","query":"secret"}),
                ),
                (
                    "owner_reveal_message",
                    serde_json::json!({"owner":"alice","reference":{"kind":"account","target":"01".repeat(16),"message_id":"01".repeat(32)}}),
                ),
                (
                    "owner_reveal_image",
                    serde_json::json!({"owner":"alice","reference":{"kind":"account","target":"01".repeat(16),"message_id":"01".repeat(32)}}),
                ),
                (
                    "owner_search_context",
                    serde_json::json!({"owner":"alice","reference":{"kind":"account","target":"01".repeat(16),"message_id":"01".repeat(32)}}),
                ),
            ] {
                fixture.app_state.app_lock().clear();
                fixture
                    .app_state
                    .session()
                    .set("entry".into(), user("alice"), "pw".into());
                let (entered, captured) = std::sync::mpsc::channel();
                *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
                let lifecycle = fixture.node.0.blocking_write();
                let webview = fixture.webview.clone();
                let pending = std::thread::spawn(move || invoke(&webview, command, body));
                let captured = captured.recv_timeout(std::time::Duration::from_secs(2));
                match change {
                    "logout" => fixture.app_state.session().clear(),
                    "relogin" => fixture.app_state.session().set(
                        "replacement".into(),
                        user("alice"),
                        "pw".into(),
                    ),
                    _ => crate::app_lock::lock_app(
                        fixture.webview.state::<AppState>(),
                        fixture.webview.state::<crate::app_lock::AppLock>(),
                    )
                    .unwrap(),
                }
                drop(lifecycle);
                let result = pending.join().unwrap();
                assert!(captured.is_ok(), "{command} captures before waiting");
                assert_eq!(
                    result.unwrap_err()["kind"],
                    "authorization",
                    "{command}: {change}"
                );
                *fixture.app_state.owner_command_captured.lock().unwrap() = None;
            }
        }
    }

    #[test]
    fn registered_own_device_and_legacy_device_history_remain_untracked() {
        use mesh_talk_core::{
            discovery::Announce,
            identity::{account::Account, device::DeviceIdentity},
        };
        let fixture = Fixture::new();
        let own = mesh_talk_core::identity::account_keystore::load(
            &fixture.root.path().join("accounts/alice/account.keystore"),
            "pw",
        )
        .unwrap();
        fixture.announce_peer(Announce::new_with_account(
            &DeviceIdentity::generate(),
            &own,
            "Own other device",
            1,
        ));
        let own_id = fixture.invoke("owner_enqueue_text", serde_json::json!({"owner":"alice", "account":own.account_id(), "text":"own sync", "replyTo":null})).unwrap();
        let status = fixture
            .invoke(
                "owner_delivery_statuses",
                serde_json::json!({"owner":"alice", "account":own.account_id(), "ids":[own_id]}),
            )
            .unwrap();
        assert_eq!(
            status,
            serde_json::json!([]),
            "own-device messages do not have an external delivery claim"
        );
        let legacy_device = DeviceIdentity::generate();
        let legacy_account = Account::generate();
        fixture.announce_peer(Announce::new_with_account(
            &legacy_device,
            &legacy_account,
            "Legacy device path",
            1,
        ));
        let legacy_id = tauri::async_runtime::block_on(async {
            let guard = fixture.node.0.write().await;
            let rt = guard.as_ref().unwrap();
            rt.handle()
                .send_dm(
                    &legacy_device.public().user_id(),
                    b"legacy device addressed",
                )
                .await
                .unwrap();
            rt.history(&legacy_device.public(), 10).unwrap()[0].id
        });
        let status = fixture.invoke("owner_delivery_statuses", serde_json::json!({"owner":"alice", "account":legacy_account.account_id(), "ids":[hex::encode(legacy_id.as_bytes())]})).unwrap();
        assert_eq!(status, serde_json::json!([]));
    }

    #[test]
    fn registered_status_query_does_not_track_real_incoming_account_message() {
        let fixture = Fixture::new();
        let remote_root = tempfile::tempdir().unwrap();
        let reservation = reserve_discovery_port();
        let port = reservation.local_addr().unwrap().port();
        let remote = tauri::async_runtime::block_on(mesh_talk_core::node::NodeRuntime::start(
            remote_root.path(),
            "sender",
            "Sender",
            "pw",
            port,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        ))
        .unwrap();
        drop(reservation);
        fixture.announce_peer(
            remote
                .handle()
                .signed_announce("Sender", remote.listen_tcp_port()),
        );
        let (announce, account, device) = {
            let guard = fixture.node.0.blocking_write();
            let rt = guard.as_ref().unwrap();
            (
                rt.handle().signed_announce("Alice", rt.listen_tcp_port()),
                rt.account_id().to_owned(),
                rt.user_id().to_owned(),
            )
        };
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .send_to(
                &mesh_talk_core::discovery::announce::encode(&announce),
                (std::net::Ipv4Addr::LOCALHOST, port),
            )
            .unwrap();
        tauri::async_runtime::block_on(async {
            let ready_by = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            tokio::time::timeout_at(ready_by, async {
                while remote.peer_public(&device).is_none() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("sender discovers the receiving device");
            crate::contact_policy::native_mesh_tests::establish_empty_dm(
                &remote.handle(),
                &device,
                ready_by,
            )
            .await;
            assert!(
                fixture
                    .node
                    .0
                    .read()
                    .await
                    .as_ref()
                    .unwrap()
                    .account_history(remote.account_id(), 10)
                    .unwrap()
                    .is_empty()
            );
            remote
                .handle()
                .send_to_account(&account, b"real incoming account message", None)
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while fixture
                    .node
                    .0
                    .write()
                    .await
                    .as_ref()
                    .unwrap()
                    .account_history(remote.account_id(), 10)
                    .unwrap()
                    .is_empty()
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("receiver records the incoming message after a single send");
        });
        let history = fixture
            .invoke(
                "owner_account_history",
                serde_json::json!({"owner":"alice", "account":remote.account_id(), "limit":10}),
            )
            .unwrap();
        assert_eq!(history.as_array().unwrap().len(), 1);
        assert_eq!(history[0]["text"], "real incoming account message");
        assert_eq!(history[0]["from_me"], false);
        let statuses = fixture.invoke("owner_delivery_statuses", serde_json::json!({"owner":"alice", "account":remote.account_id(), "ids":[history[0]["id"]]})).unwrap();
        assert_eq!(statuses, serde_json::json!([]));
        tauri::async_runtime::block_on(remote.stop());
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let runtime = self.node.0.blocking_write().take();
            if let Some(runtime) = runtime {
                tauri::async_runtime::block_on(runtime.stop());
            }
        }
    }

    fn invoke(
        webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
        cmd: &str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, serde_json::Value> {
        tauri::test::get_ipc_response(
            webview,
            tauri::webview::InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: tauri::ipc::InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.into(),
            },
        )
        .map(|body| body.deserialize::<serde_json::Value>().unwrap())
    }

    #[test]
    fn registered_camera_video_stages_binary_under_the_recorded_name() {
        let fixture = Fixture::new();
        let write = |name: &'static str| {
            let mut request = tauri::webview::InvokeRequest {
                cmd: "write_camera_video".into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: tauri::ipc::InvokeBody::Raw(b"....ftypisom".to_vec()),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.into(),
            };
            request
                .headers
                .insert("x-video-name", name.parse().unwrap());
            tauri::test::get_ipc_response(&fixture.webview, request)
        };
        assert!(write("../video-1.mp4").is_err());
        assert!(write("video-1.webm").is_err());
        let path = write("video-1.mp4")
            .unwrap()
            .deserialize::<String>()
            .unwrap();
        assert!(std::path::Path::new(&path).ends_with("video-1.mp4"));
        assert_eq!(std::fs::read(&path).unwrap(), b"....ftypisom");
        fixture
            .invoke("delete_temp_file", serde_json::json!({"path":path}))
            .unwrap();
        assert!(!std::path::Path::new(&path).exists());
    }

    #[test]
    fn registered_channel_enqueues_return_exact_ids_and_reject_retired_owners() {
        let fixture = Fixture::new();
        let channel = fixture
            .invoke(
                "create_channel",
                serde_json::json!({"name":"Acceptance", "memberAccountIds":[]}),
            )
            .unwrap();
        let path = fixture.root.path().join("photo.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nphoto").unwrap();
        let cases = [
            (
                "owner_enqueue_channel_text",
                serde_json::json!({"owner":"alice","channelId":channel,"text":"kk","replyTo":null}),
            ),
            (
                "owner_enqueue_channel_sticker",
                serde_json::json!({"owner":"alice","channelId":channel,"stickerId":"heart","fallback":"heart"}),
            ),
            (
                "owner_enqueue_channel_file",
                serde_json::json!({"owner":"alice","channelId":channel,"path":path,"media":true}),
            ),
        ];
        let mut ids = Vec::new();
        for (command, body) in cases {
            let accepted = fixture.invoke(command, body.clone()).unwrap();
            let id = if command.ends_with("file") {
                accepted["id"].clone()
            } else {
                accepted
            };
            assert_eq!(id.as_str().unwrap().len(), 64);
            ids.push(id);
            let mut retired = body;
            retired["owner"] = serde_json::json!("retired");
            assert!(fixture.invoke(command, retired).is_err());
        }
        let history = fixture
            .invoke(
                "channel_history",
                serde_json::json!({"channelId":channel,"limit":10}),
            )
            .unwrap();
        for id in ids {
            assert!(
                history
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["id"] == id)
            );
        }
    }

    #[test]
    fn registered_enqueues_return_stable_ids_and_exact_scope_awaiting_statuses() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let text = fixture.invoke("owner_enqueue_text", serde_json::json!({"owner":"alice", "account":account, "text":"durable offline", "replyTo":null})).unwrap();
        let sticker = fixture.invoke("owner_enqueue_sticker", serde_json::json!({"owner":"alice", "account":account, "stickerId":"wave", "fallback":"hello"})).unwrap();
        let path = fixture.root.path().join("card.txt");
        std::fs::write(&path, b"card bytes").unwrap();
        let file = fixture
            .invoke(
                "owner_enqueue_file",
                serde_json::json!({"owner":"alice", "account":account, "path":path, "media":false}),
            )
            .unwrap();
        let ids = vec![text, sticker, file["id"].clone()];
        assert!(ids.iter().all(|id| id.as_str().unwrap().len() == 64));
        assert_eq!(file["fileConv"].as_str().unwrap().len(), 64);
        let statuses = fixture
            .invoke(
                "owner_delivery_statuses",
                serde_json::json!({"owner":"alice", "account":account, "ids":ids}),
            )
            .unwrap();
        assert_eq!(statuses.as_array().unwrap().len(), 3);
        assert!(
            statuses
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["status"] == "awaiting")
        );
        // This fixture owns a live runtime. Local scheduling can run before
        // this snapshot even though the remote recipient cannot issue a receipt.
        for item in statuses.as_array().unwrap() {
            assert!(ids.contains(&item["id"]));
            if let Some(observation) = item.get("observation") {
                assert!(
                    observation
                        .as_object()
                        .unwrap()
                        .keys()
                        .all(|key| matches!(key.as_str(), "kind" | "age_ms" | "reason"))
                );
                if let Some(reason) = observation.get("reason") {
                    assert!(matches!(
                        reason.as_str(),
                        Some("post_office_disabled" | "no_known_route" | "attempt_timed_out")
                    ));
                }
                assert!(matches!(
                    observation["kind"].as_str(),
                    Some("attempting" | "retry_scheduled")
                ));
                assert!(observation["age_ms"].as_u64().is_some());
            }
        }
        let file_status = statuses
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == file["id"])
            .unwrap();
        assert_eq!(
            file_status["file_progress"],
            serde_json::json!({
                "done": 0,
                "total": 1,
                "delivered": false
            })
        );
        let history = fixture
            .invoke(
                "owner_account_history",
                serde_json::json!({"owner":"alice", "account":account, "limit":500}),
            )
            .unwrap();
        let history_ids: Vec<_> = history
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].clone())
            .collect();
        assert_eq!(history_ids.len(), 3);
        assert!(ids.iter().all(|id| history_ids.contains(id)));
        let elsewhere = fixture
            .invoke(
                "owner_delivery_statuses",
                serde_json::json!({"owner":"alice", "account":"11".repeat(16), "ids":ids}),
            )
            .unwrap();
        assert_eq!(elsewhere, serde_json::json!([]));
        let malformed = fixture
            .invoke(
                "owner_delivery_statuses",
                serde_json::json!({"owner":"alice", "account":account, "ids":["not-hex"]}),
            )
            .unwrap_err();
        assert_eq!(malformed["kind"], "invalid-input");
        let too_many = fixture.invoke("owner_delivery_statuses", serde_json::json!({"owner":"alice", "account":account, "ids":vec!["11".repeat(32);257]})).unwrap_err();
        assert_eq!(too_many["kind"], "invalid-input");
        let input = fixture.invoke("owner_enqueue_text", serde_json::json!({"owner":"alice", "account":account, "text":"x".repeat(128*1024), "replyTo":null})).unwrap_err();
        assert_eq!(input["kind"], "invalid-input");
        assert!(fixture.invoke("owner_enqueue_text", serde_json::json!({"owner":"bob", "account":account, "text":"reject", "replyTo":null})).is_err());
        fixture.app_state.session().clear();
        assert!(
            fixture
                .invoke(
                    "owner_delivery_statuses",
                    serde_json::json!({"owner":"alice", "account":account, "ids":ids})
                )
                .is_err()
        );
    }

    #[test]
    fn registered_sync_mutations_reject_a_different_session_before_persisting() {
        let fixture = Fixture::new();
        let before = fixture.sync_documents();
        fixture
            .app_state
            .session()
            .set("b".into(), user("bob"), "pw".into());
        for (command, body) in [
            (
                "set_device_sync_category",
                serde_json::json!({"owner":"alice","category":"history", "enabled":false}),
            ),
            (
                "set_account_preference",
                serde_json::json!({"owner":"alice","expectedAccount":fixture.node.0.blocking_read().as_ref().unwrap().account_id(),"category":"appearance", "key":"theme", "value":"dark"}),
            ),
        ] {
            let result = fixture.invoke(command, body);
            assert!(
                result.is_err(),
                "{command} accepted a mismatched runtime owner: {result:?}"
            );
            assert_eq!(result.unwrap_err()["kind"], "authorization");
        }
        let guard = fixture.node.0.blocking_write();
        let node = guard.as_ref().unwrap().handle();
        assert!(node.device_sync_policy().history);
        assert!(
            node.account_preferences(mesh_talk_core::node::SyncCategory::Appearance)
                .is_empty()
        );
        drop(guard);
        assert_eq!(fixture.sync_documents(), before);
    }

    #[test]
    fn legacy_account_sends_preserve_null_results_and_durable_history() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        for (command, body) in [
            (
                "send_to_account",
                serde_json::json!({"account":account,"text":"legacy text","replyTo":null}),
            ),
            (
                "send_sticker",
                serde_json::json!({"convId":account,"stickerId":"wave","fallback":"hello","isChannel":false}),
            ),
        ] {
            assert_eq!(
                fixture.invoke(command, body).unwrap(),
                serde_json::Value::Null
            );
        }
        let path = fixture.root.path().join("legacy-file.txt");
        std::fs::write(&path, b"legacy file content").unwrap();
        let file_conv = fixture
            .invoke(
                "send_file_to_account",
                serde_json::json!({"account":account,"path":path,"media":false}),
            )
            .unwrap();
        let bytes = hex::decode(file_conv.as_str().unwrap()).unwrap();
        assert_eq!(bytes.len(), 32);
        assert!(
            path.exists(),
            "ordinary user source files must remain intact"
        );
        let runtime = fixture.node.0.blocking_write();
        assert_eq!(
            runtime
                .as_ref()
                .unwrap()
                .account_history(&account, 10)
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn legacy_account_sends_reject_a_runtime_from_another_session() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let path = fixture.root.path().join("must-not-stage.txt");
        std::fs::write(&path, b"old runtime must not stage this file").unwrap();
        fixture
            .app_state
            .session()
            .set("bob-token".into(), user("bob"), "pw".into());
        for (command, body) in [
            (
                "send_file_to_account",
                serde_json::json!({"account":account,"path":path,"media":false}),
            ),
            (
                "send_to_account",
                serde_json::json!({"account":account,"text":"must not send","replyTo":null}),
            ),
            (
                "send_sticker",
                serde_json::json!({"convId":account,"stickerId":"wave","fallback":"hello","isChannel":false}),
            ),
        ] {
            let result = fixture.invoke(command, body);
            assert_eq!(result.unwrap_err()["kind"], "authorization", "{command}");
        }
        let runtime = fixture.node.0.blocking_write();
        assert!(
            runtime
                .as_ref()
                .unwrap()
                .account_history(&account, 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn canceled_blocking_waiter_keeps_runtime_owned_until_writer_finishes() {
        let fixture = Fixture::new();
        let admission = crate::runtime_admission::RuntimeAdmission::capture_current(
            &fixture.app_state,
            &fixture.node,
        )
        .unwrap();
        let (entered, waiting) = std::sync::mpsc::channel();
        let (release, proceed) = std::sync::mpsc::channel();
        let (finished, done) = std::sync::mpsc::channel();
        tauri::async_runtime::block_on(async {
            let pending = tokio::spawn(async move {
                admission
                    .blocking(move |_, _| {
                        entered.send(()).unwrap();
                        proceed.recv().unwrap();
                        finished.send(()).unwrap();
                        Ok(())
                    })
                    .await
            });
            waiting
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            pending.abort();
            assert!(pending.await.unwrap_err().is_cancelled());
            assert!(
                fixture.node.0.try_write().is_err(),
                "retirement must wait for the real writer after cancellation"
            );
            release.send(()).unwrap();
        });
        done.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        // The writer releases session and runtime guards before retirement proceeds.
        drop(fixture.node.0.blocking_write());
    }

    #[test]
    fn registered_channel_metadata_preserves_versions_and_owner_admission() {
        use tauri::Manager;
        let started = std::time::Instant::now();
        eprintln!(
            "metadata IPC phase=fixture-start elapsed={:?}",
            started.elapsed()
        );
        let fixture = Fixture::new();
        eprintln!(
            "metadata IPC phase=fixture-ready elapsed={:?}",
            started.elapsed()
        );
        let invoke = |command: &str, body: serde_json::Value| {
            eprintln!(
                "metadata IPC phase=invoke-start command={command} elapsed={:?}",
                started.elapsed()
            );
            let result = fixture.invoke(command, body);
            eprintln!(
                "metadata IPC phase=invoke-finished command={command} ok={} elapsed={:?}",
                result.is_ok(),
                started.elapsed()
            );
            result
        };
        let channel = invoke(
            "create_channel",
            serde_json::json!({"name":"Group metadata", "memberAccountIds":[]}),
        )
        .unwrap();
        eprintln!(
            "metadata IPC phase=account-read elapsed={:?}",
            started.elapsed()
        );
        let account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let args =
            serde_json::json!({"owner":"alice", "expectedAccount":account, "channelId":channel});
        // A successful mutation returns one bounded read. Resume that same
        // registered getter while it explicitly reports unfinished indexing,
        // just as the metadata settings UI does after saving.
        let settled = |mut value: serde_json::Value| {
            for _ in 0..128 {
                if !value["query_pending"].as_bool().unwrap() {
                    return value;
                }
                assert!(value["cover"].is_null());
                assert!(value["announcement"].is_null());
                assert!(value["announcement_history"].as_array().unwrap().is_empty());
                value = invoke("channel_metadata", args.clone()).unwrap();
            }
            panic!("registered metadata query must finish its bounded continuation");
        };
        let initial = settled(invoke("channel_metadata", args.clone()).unwrap());
        assert!(initial["announcement"].is_null());
        let mut publish = args.clone();
        publish["content"] = "Welcome".into();
        publish["expectedRevision"] = serde_json::Value::Null;
        let saved = settled(invoke("set_channel_announcement", publish.clone()).unwrap());
        assert_eq!(saved["announcement"]["content"], "Welcome");
        assert!(
            invoke("set_channel_announcement", publish.clone()).is_err(),
            "a stale editor cannot overwrite a published version"
        );
        let mut wrong = args.clone();
        wrong["expectedAccount"] = "another-account".into();
        assert_eq!(
            invoke("channel_metadata", wrong).unwrap_err()["kind"],
            "authorization"
        );
        publish["expectedRevision"] = saved["announcement"]["revision"].clone();
        publish["content"] = serde_json::Value::Null;
        let cleared = settled(invoke("set_channel_announcement", publish.clone()).unwrap());
        assert!(cleared["announcement"]["content"].is_null());
        assert_ne!(
            cleared["announcement"]["revision"],
            saved["announcement"]["revision"]
        );
        let rule = serde_json::json!({"owner":"alice","expectedAccount":account,"convId":channel,"isChannel":true,"decision":"enable","revision":null});
        assert_eq!(
            invoke("recall_policy", rule.clone()).unwrap()["enabled"],
            false
        );
        invoke("change_recall_policy", rule.clone()).unwrap();
        let mut current = invoke("recall_policy", rule.clone()).unwrap();
        for _ in 0..128 {
            if current["loading"] == false {
                break;
            }
            current = invoke("recall_policy", rule.clone()).unwrap();
        }
        assert_eq!(current["enabled"], true);
        assert!(invoke("change_recall_policy", rule.clone()).is_err());
        eprintln!(
            "metadata IPC phase=lock-start elapsed={:?}",
            started.elapsed()
        );
        crate::app_lock::lock_app(
            fixture.webview.state::<AppState>(),
            fixture.webview.state::<crate::app_lock::AppLock>(),
        )
        .unwrap();
        assert_eq!(
            invoke("change_recall_policy", rule).unwrap_err()["kind"],
            "authorization"
        );
        assert_eq!(
            invoke("channel_metadata", args).unwrap_err()["kind"],
            "authorization"
        );
        assert_eq!(
            invoke("set_channel_announcement", publish).unwrap_err()["kind"],
            "authorization"
        );
        eprintln!(
            "metadata IPC phase=retire-start elapsed={:?}",
            started.elapsed()
        );
        drop(fixture);
        eprintln!("metadata IPC phase=retired elapsed={:?}", started.elapsed());
    }

    #[test]
    fn registered_channel_history_policy_round_trips_and_rejects_locked_mutation() {
        use tauri::Manager;
        let fixture = Fixture::new();
        let channel = fixture
            .invoke(
                "create_channel",
                serde_json::json!({"name":"History settings", "memberAccountIds":[]}),
            )
            .unwrap();
        for policy in [
            "off",
            "last_ten",
            "last_three_days",
            "last_ten_within_three_days",
        ] {
            fixture
                .invoke(
                    "set_channel_history_policy",
                    serde_json::json!({"channelId":channel,"policy":policy}),
                )
                .unwrap();
            let info = fixture
                .invoke("channel_members", serde_json::json!({"channelId":channel}))
                .unwrap();
            assert_eq!(info["history_policy"], policy);
        }
        assert!(
            fixture
                .invoke(
                    "set_channel_history_policy",
                    serde_json::json!({"channelId":channel,"policy":"unbounded"})
                )
                .is_err()
        );
        crate::app_lock::lock_app(
            fixture.webview.state::<AppState>(),
            fixture.webview.state::<crate::app_lock::AppLock>(),
        )
        .unwrap();
        assert_eq!(
            fixture
                .invoke(
                    "set_channel_history_policy",
                    serde_json::json!({"channelId":channel,"policy":"off"})
                )
                .unwrap_err()["kind"],
            "authorization"
        );
        let runtime = fixture.node.0.blocking_read();
        let channel_id = crate::chat_commands::parse_channel_id(channel.as_str().unwrap()).unwrap();
        assert_eq!(
            runtime
                .as_ref()
                .unwrap()
                .handle()
                .channel_history_policy(channel_id)
                .unwrap(),
            mesh_talk_core::channel::HistoryPolicy::LastTenWithinThreeDays
        );
    }

    #[test]
    fn queued_channel_mutation_rejects_lock_and_same_owner_relogin() {
        use tauri::Manager;
        let fixture = Fixture::new();
        let channel = "11".repeat(32);
        let expected_account = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let cases = [
            (
                "owner_create_channel",
                serde_json::json!({"owner":"alice", "expectedAccount":expected_account, "name":"Must not create", "memberAccountIds":[]}),
            ),
            (
                "owner_new_account_group_operation_id",
                serde_json::json!({"owner":"alice", "expectedAccount":expected_account}),
            ),
            (
                "owner_account_group_operation_status",
                serde_json::json!({"owner":"alice", "expectedAccount":expected_account, "operationId":"12".repeat(32)}),
            ),
            (
                "owner_list_account_group_operations",
                serde_json::json!({"owner":"alice", "expectedAccount":expected_account, "pendingOnly":true, "limit":20}),
            ),
            (
                "owner_submit_account_group_control",
                serde_json::json!({"owner":"alice", "expectedAccount":expected_account, "operationId":"12".repeat(32), "channelId":channel, "operation":{"kind":"rename","name":"Must not admit"}}),
            ),
            (
                "owner_cancel_account_group_operation",
                serde_json::json!({"owner":"alice", "expectedAccount":expected_account, "operationId":"12".repeat(32)}),
            ),
            (
                "write_temp_file",
                serde_json::json!({"bytes":[],"ext":"png"}),
            ),
            ("rescan_peers", serde_json::json!({})),
            (
                "probe_peer_endpoint",
                serde_json::json!({"host":"127.0.0.1","port":47474}),
            ),
            (
                "create_channel",
                serde_json::json!({"name":"must not create", "memberAccountIds":[]}),
            ),
            (
                "rename_channel",
                serde_json::json!({"channelId":channel, "name":"must not rename"}),
            ),
            (
                "set_channel_history_policy",
                serde_json::json!({"channelId":channel,"policy":"off"}),
            ),
            (
                "set_channel_replica_enabled",
                serde_json::json!({"channelId":channel,"enabled":false}),
            ),
            (
                "add_channel_member",
                serde_json::json!({"channelId":channel,"memberId":"peer"}),
            ),
            (
                "remove_channel_member",
                serde_json::json!({"channelId":channel,"memberId":"peer"}),
            ),
            (
                "remove_channel_account_members",
                serde_json::json!({"channelId":channel,"accountId":"peer-account"}),
            ),
            (
                "transfer_channel_owner",
                serde_json::json!({"channelId":channel,"memberId":"peer"}),
            ),
            ("leave_channel", serde_json::json!({"channelId":channel})),
            (
                "accept_channel_invite",
                serde_json::json!({"channelId":channel}),
            ),
            ("dissolve_channel", serde_json::json!({"channelId":channel})),
            (
                "send_channel_message",
                serde_json::json!({"channelId":channel,"text":"queued"}),
            ),
            (
                "react_channel",
                serde_json::json!({"channelId":channel,"target":channel,"emoji":"x","remove":false}),
            ),
            (
                "send_dm",
                serde_json::json!({"recipient":"peer","text":"queued"}),
            ),
            (
                "send_call_signal",
                serde_json::json!({"target":"peer","payload":"queued"}),
            ),
            (
                "react_dm",
                serde_json::json!({"recipient":"peer","target":channel,"emoji":"x","remove":false}),
            ),
            (
                "react_account",
                serde_json::json!({"account":"peer","target":channel,"emoji":"x","remove":false}),
            ),
            (
                "delete_message",
                serde_json::json!({"convId":channel,"target":channel,"isChannel":true}),
            ),
            (
                "recall_message",
                serde_json::json!({"convId":channel,"target":channel,"isChannel":true}),
            ),
            (
                "clear_conversation",
                serde_json::json!({"convId":channel,"isChannel":true}),
            ),
            ("start_linking", serde_json::json!({})),
            ("stop_linking", serde_json::json!({})),
            (
                "link_device",
                serde_json::json!({"peer":"peer","code":"unused"}),
            ),
            ("rekey_account", serde_json::json!({})),
            (
                "publish_avatar",
                serde_json::json!({"owner":"alice","expectedAccount":fixture.node.0.blocking_read().as_ref().unwrap().account_id(),"avatar":"queued"}),
            ),
            (
                "set_attachment_global_auto",
                serde_json::json!({"auto":false}),
            ),
            (
                "set_attachment_group_auto",
                serde_json::json!({"group":channel,"auto":true}),
            ),
            ("set_attachment_auto_limit", serde_json::json!({"mib":10})),
            (
                "set_attachment_contact_auto",
                serde_json::json!({"account":"peer","auto":false}),
            ),
            (
                "decide_attachment",
                serde_json::json!({"fileConv":channel,"accept":true}),
            ),
            (
                "send_file_dm",
                serde_json::json!({"recipient":"peer","path":"unused","media":false}),
            ),
            (
                "send_file_channel",
                serde_json::json!({"channelId":channel,"path":"unused","media":false}),
            ),
            (
                "save_file",
                serde_json::json!({"fileConv":channel,"dest":"unused"}),
            ),
            (
                "save_file_to_dir",
                serde_json::json!({"fileConv":channel,"dir":"unused"}),
            ),
        ];
        for lock in [true, false] {
            for (command, body) in &cases {
                fixture.app_state.app_lock().clear();
                if matches!(*command, "start_linking" | "link_device") {
                    fixture
                        .app_state
                        .app_lock()
                        .set_identity_verifier(|| Ok(()));
                }
                let (entered_tx, entered_rx) = std::sync::mpsc::channel();
                *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
                let lifecycle = fixture.node.0.blocking_write();
                let webview = fixture.webview.clone();
                let command = *command;
                let body = body.clone();
                let pending = std::thread::spawn(move || invoke(&webview, command, body));
                let captured = entered_rx.recv_timeout(std::time::Duration::from_secs(2));
                if lock {
                    crate::app_lock::lock_app(
                        fixture.webview.state::<AppState>(),
                        fixture.webview.state::<crate::app_lock::AppLock>(),
                    )
                    .unwrap();
                } else {
                    fixture.app_state.session().set(
                        "replacement".into(),
                        user("alice"),
                        "pw".into(),
                    );
                }
                drop(lifecycle);
                let result = pending.join().unwrap();
                assert!(
                    captured.is_ok(),
                    "{command} must capture entry authority before waiting"
                );
                assert_eq!(
                    result.unwrap_err()["kind"],
                    "authorization",
                    "queued {command}, lock={lock}"
                );
                assert!(
                    fixture
                        .node
                        .0
                        .blocking_write()
                        .as_ref()
                        .unwrap()
                        .list_channels()
                        .unwrap()
                        .is_empty()
                );
            }
        }
    }

    fn account_profile_command_cases(owner: &str) -> Vec<(&'static str, serde_json::Value)> {
        vec![
            (
                "set_personal_status",
                serde_json::json!({"owner":owner,"status":null}),
            ),
            (
                "get_account_profile",
                serde_json::json!({"owner":owner,"accountId":"00".repeat(16)}),
            ),
            (
                "save_account_bio",
                serde_json::json!({"owner":owner,"bio":"Hello"}),
            ),
        ]
    }

    #[test]
    fn registered_account_profile_commands_reject_wrong_owner_and_locked_app() {
        use tauri::Manager;
        let fixture = Fixture::new();
        for (command, body) in account_profile_command_cases("bob") {
            let response = fixture.invoke(command, body);
            assert!(
                matches!(response, Err(ref error) if error["kind"] == "authorization"),
                "profile commands must reject another owner before reading profiles"
            );
        }
        crate::app_lock::lock_app(
            fixture.webview.state::<AppState>(),
            fixture.webview.state::<crate::app_lock::AppLock>(),
        )
        .unwrap();
        for (command, body) in account_profile_command_cases("alice") {
            let response = fixture.invoke(command, body);
            assert!(
                matches!(response, Err(ref error) if error["kind"] == "authorization"),
                "profile commands must reject a locked app before reading or saving profiles"
            );
        }
    }

    #[test]
    fn account_profile_save_returns_after_local_commit_with_a_stalled_peer() {
        use mesh_talk_core::identity::{account::Account, device::DeviceIdentity};
        use std::sync::atomic::{AtomicBool, Ordering};
        let fixture = Fixture::new();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let release = std::sync::Arc::new(AtomicBool::new(false));
        let released = release.clone();
        let stalled = std::thread::spawn(move || {
            let mut sockets = Vec::new();
            while !released.load(Ordering::Acquire) {
                if let Ok((socket, _)) = listener.accept() {
                    sockets.push(socket);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let peer = DeviceIdentity::generate();
        let account = Account::generate();
        fixture.announce_peer(mesh_talk_core::discovery::Announce::new_with_account(
            &peer, &account, "Stalled", port,
        ));
        fixture.invoke("owner_enqueue_text",serde_json::json!({"owner":"alice","account":account.account_id(),"text":"grant contact","replyTo":null})).unwrap();
        let own = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let _card = fixture
            .invoke(
                "get_account_profile",
                serde_json::json!({"owner":"alice","accountId":own}),
            )
            .unwrap();
        let webview = fixture.webview.clone();
        let (completed, result) = std::sync::mpsc::channel();
        let publishing = std::thread::spawn(move || {
            completed
                .send(invoke(
                    &webview,
                    "save_account_bio",
                    serde_json::json!({"owner":"alice","bio":"Public profile"}),
                ))
                .unwrap();
        });
        let accepted = result.recv_timeout(std::time::Duration::from_secs(1));
        let responsive = fixture
            .invoke("owner_node_identity", serde_json::json!({"owner":"alice"}))
            .is_ok();
        release.store(true, Ordering::Release);
        stalled.join().unwrap();
        publishing.join().unwrap();
        assert!(
            accepted.is_ok_and(|value| value.is_ok()),
            "saving a locally committed profile must not wait for a peer handshake"
        );
        assert!(responsive, "profile fanout must preserve node observations");
    }

    #[test]
    fn registered_account_profile_commands_save_bio_without_accepting_identity_edits() {
        let fixture = Fixture::new();
        let own_id = fixture
            .node
            .0
            .blocking_read()
            .as_ref()
            .unwrap()
            .account_id()
            .to_owned();
        let get = || {
            fixture
                .invoke(
                    "get_account_profile",
                    serde_json::json!({"owner":"alice","accountId":own_id}),
                )
                .unwrap()
        };
        let initial = get();
        fixture.invoke("save_account_bio", serde_json::json!({"owner":"alice","bio":"Public bio","displayName":"Forged name","createdAtMs":42})).unwrap();
        let saved = get();
        assert_eq!(saved["bio"], "Public bio");
        assert_eq!(saved["display_name"], initial["display_name"]);
        assert_eq!(saved["created_at_ms"], initial["created_at_ms"]);
        fixture.invoke("set_personal_status", serde_json::json!({
            "owner":"alice", "status":{"emoji":"🎧","preset":"music","name":"","message":"Jazz"}
        })).unwrap();
        let active = get();
        assert_eq!(active["status"]["message"], "Jazz");
        assert!(active["status"]["expires_at_ms"].as_u64().is_some());
        assert_eq!(active["bio"], "Public bio");
        fixture
            .invoke(
                "set_personal_status",
                serde_json::json!({"owner":"alice","status":null}),
            )
            .unwrap();
        assert_eq!(get(), saved);
        for field in [
            "signed_json",
            "introductions",
            "witnesses",
            "revision",
            "avatar",
        ] {
            assert!(saved.get(field).is_none(), "retired field: {field}");
        }
        for command in [
            "get_trust_card",
            "publish_trust_card",
            "import_trust_artifact",
            "create_trust_introduction",
            "witness_trust_creation",
        ] {
            assert!(
                fixture
                    .invoke(command, serde_json::json!({"owner":"alice"}))
                    .is_err(),
                "retired command: {command}"
            );
        }
    }

    #[test]
    fn registered_account_profile_commands_reject_replaced_queued_authority() {
        use tauri::Manager;
        let fixture = Fixture::new();
        for change in ["relogin", "logout", "lock"] {
            for (command, body) in account_profile_command_cases("alice") {
                fixture.app_state.app_lock().clear();
                fixture
                    .app_state
                    .session()
                    .set("entry".into(), user("alice"), "pw".into());
                let (entered, captured) = std::sync::mpsc::channel();
                *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
                let lifecycle = fixture.node.0.blocking_write();
                let webview = fixture.webview.clone();
                let pending = std::thread::spawn(move || invoke(&webview, command, body));
                let captured = captured.recv_timeout(std::time::Duration::from_secs(2));
                match change {
                    "logout" => fixture.app_state.session().clear(),
                    "relogin" => fixture.app_state.session().set(
                        "replacement".into(),
                        user("alice"),
                        "pw".into(),
                    ),
                    _ => crate::app_lock::lock_app(
                        fixture.webview.state::<AppState>(),
                        fixture.webview.state::<crate::app_lock::AppLock>(),
                    )
                    .unwrap(),
                }
                drop(lifecycle);
                let result = pending.join().unwrap();
                assert!(
                    captured.is_ok(),
                    "profile commands must capture authority before waiting"
                );
                assert!(
                    matches!(result, Err(ref error) if error["kind"] == "authorization"),
                    "profile commands must reject retired authority after {change}"
                );
                *fixture.app_state.owner_command_captured.lock().unwrap() = None;
            }
        }
    }

    #[test]
    fn private_trust_commands_reject_uncertified_device_without_rewriting_history() {
        let fixture = Fixture::new();
        let trust_path =
            crate::config_store::account_path(&crate::data_dir(), "alice", "trust.json").unwrap();
        let before = std::fs::read(&trust_path).ok();
        for (command, body) in [
            (
                "get_trust",
                serde_json::json!({"owner":"alice","accountId":"claimed-account","currentFingerprint":"claimed-device"}),
            ),
            (
                "mark_verified",
                serde_json::json!({"owner":"alice","accountId":"claimed-account","fingerprint":"claimed-device"}),
            ),
        ] {
            assert_eq!(
                fixture.invoke(command, body).unwrap_err()["kind"],
                "authorization"
            );
            assert_eq!(std::fs::read(&trust_path).ok(), before);
        }
    }

    #[test]
    fn registered_plaintext_and_trust_commands_reject_replaced_entry_authority() {
        use tauri::Manager;
        let fixture = Fixture::new();
        let trust_path =
            crate::config_store::account_path(&crate::data_dir(), "alice", "trust.json").unwrap();
        let before = std::fs::read(&trust_path).ok();
        for change in ["relogin", "logout", "lock"] {
            for (command, body) in [
                ("search", serde_json::json!({"query":"private"})),
                ("read_file", serde_json::json!({"fileConv":"00".repeat(32)})),
                (
                    "read_media",
                    serde_json::json!({"fileConv":"00".repeat(32)}),
                ),
                (
                    "read_media_preview",
                    serde_json::json!({"fileConv":"00".repeat(32)}),
                ),
                (
                    "mark_verified",
                    serde_json::json!({"owner":"alice","accountId":"contact","fingerprint":"fp"}),
                ),
                (
                    "get_trust",
                    serde_json::json!({"owner":"alice","accountId":"contact","currentFingerprint":"fp"}),
                ),
            ] {
                fixture.app_state.app_lock().clear();
                fixture
                    .app_state
                    .session()
                    .set("entry".into(), user("alice"), "pw".into());
                let (entered, captured) = std::sync::mpsc::channel();
                *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
                let lifecycle = fixture.node.0.blocking_write();
                let webview = fixture.webview.clone();
                let pending = std::thread::spawn(move || invoke(&webview, command, body));
                let captured = captured.recv_timeout(std::time::Duration::from_secs(2));
                match change {
                    "logout" => fixture.app_state.session().clear(),
                    "relogin" => fixture.app_state.session().set(
                        "replacement".into(),
                        user("alice"),
                        "pw".into(),
                    ),
                    _ => crate::app_lock::lock_app(
                        fixture.webview.state::<AppState>(),
                        fixture.webview.state::<crate::app_lock::AppLock>(),
                    )
                    .unwrap(),
                }
                drop(lifecycle);
                let result = pending.join().unwrap();
                assert!(
                    captured.is_ok(),
                    "{command} must capture authority before waiting"
                );
                assert_eq!(
                    result.unwrap_err()["kind"],
                    "authorization",
                    "{command}: {change}"
                );
                assert_eq!(std::fs::read(&trust_path).ok(), before);
                *fixture.app_state.owner_command_captured.lock().unwrap() = None;
            }
        }
    }

    #[test]
    fn registered_commands_queued_behind_lifecycle_lock_reject_same_owner_new_generation() {
        let fixture = Fixture::new();
        let before = fixture.sync_documents();
        let cases = [
            (
                "get_device_sync_policy",
                serde_json::json!({"owner":"alice"}),
            ),
            (
                "get_device_sync_status",
                serde_json::json!({"owner":"alice"}),
            ),
            (
                "get_device_hostnames",
                serde_json::json!({"owner":"alice", "expectedAccount":fixture.node.0.blocking_read().as_ref().unwrap().account_id()}),
            ),
            (
                "set_device_sync_category",
                serde_json::json!({"owner":"alice","category":"history", "enabled":false}),
            ),
            (
                "get_account_preferences",
                serde_json::json!({"owner":"alice","category":"appearance"}),
            ),
            (
                "set_account_preference",
                serde_json::json!({"owner":"alice","expectedAccount":fixture.node.0.blocking_read().as_ref().unwrap().account_id(),"category":"appearance", "key":"theme", "value":"dark"}),
            ),
            (
                "send_file_to_account",
                serde_json::json!({"account":"11".repeat(16),"path":"unused","media":false}),
            ),
            (
                "send_to_account",
                serde_json::json!({"account":"11".repeat(16),"text":"queued","replyTo":null}),
            ),
            (
                "send_sticker",
                serde_json::json!({"convId":"11".repeat(16),"stickerId":"wave","fallback":"hello","isChannel":false}),
            ),
            ("owner_node_identity", serde_json::json!({"owner":"alice"})),
            (
                "owner_account_history",
                serde_json::json!({"owner":"alice","account":"11".repeat(16),"limit":10}),
            ),
            (
                "owner_delivery_statuses",
                serde_json::json!({"owner":"alice","account":"11".repeat(16),"ids":[]}),
            ),
            (
                "owner_enqueue_text",
                serde_json::json!({"owner":"alice","account":"11".repeat(16),"text":"queued","replyTo":null}),
            ),
            (
                "owner_enqueue_sticker",
                serde_json::json!({"owner":"alice","account":"11".repeat(16),"stickerId":"wave","fallback":"hello"}),
            ),
            (
                "owner_enqueue_file",
                serde_json::json!({"owner":"alice","account":"11".repeat(16),"path":"unused","media":false}),
            ),
        ];
        for (command, body) in cases {
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
            let lifecycle = fixture.node.0.blocking_write();
            let webview = fixture.webview.clone();
            let pending = std::thread::spawn(move || invoke(&webview, command, body));
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            fixture.app_state.session().clear();
            fixture
                .app_state
                .session()
                .set("new".into(), user("alice"), "pw".into());
            drop(lifecycle);
            let error = pending.join().unwrap().unwrap_err();
            assert_eq!(error["kind"], "authorization", "queued {command}");
            *fixture.app_state.owner_command_captured.lock().unwrap() = None;
        }
        let guard = fixture.node.0.blocking_write();
        let node = guard.as_ref().unwrap().handle();
        assert!(node.device_sync_policy().history);
        assert!(
            node.account_preferences(mesh_talk_core::node::SyncCategory::Appearance)
                .is_empty()
        );
        drop(guard);
        assert_eq!(fixture.sync_documents(), before);
    }

    #[test]
    fn registered_sync_mutations_queued_before_logout_or_lock_do_not_write() {
        use tauri::Manager;
        let fixture = Fixture::new();
        let before = fixture.sync_documents();
        let commands = [
            (
                "set_device_sync_category",
                serde_json::json!({"owner":"alice","category":"history", "enabled":false}),
            ),
            (
                "set_account_preference",
                serde_json::json!({"owner":"alice","expectedAccount":fixture.node.0.blocking_read().as_ref().unwrap().account_id(),"category":"appearance", "key":"theme", "value":"dark"}),
            ),
        ];
        for lock in [false, true] {
            for (command, body) in &commands {
                fixture.app_state.app_lock().clear();
                fixture
                    .app_state
                    .session()
                    .set("a".into(), user("alice"), "pw".into());
                let (entered_tx, entered_rx) = std::sync::mpsc::channel();
                *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
                let lifecycle = fixture.node.0.blocking_write();
                let webview = fixture.webview.clone();
                let command = *command;
                let body = body.clone();
                let pending = std::thread::spawn(move || invoke(&webview, command, body));
                entered_rx
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                if lock {
                    crate::app_lock::lock_app(
                        fixture.webview.state::<AppState>(),
                        fixture.webview.state::<crate::app_lock::AppLock>(),
                    )
                    .unwrap();
                } else {
                    fixture.app_state.session().clear();
                }
                drop(lifecycle);
                let error = pending.join().unwrap().unwrap_err();
                assert_eq!(
                    error["kind"], "authorization",
                    "queued {command}, lock={lock}"
                );
                *fixture.app_state.owner_command_captured.lock().unwrap() = None;
            }
        }
        let guard = fixture.node.0.blocking_write();
        let node = guard.as_ref().unwrap().handle();
        assert!(node.device_sync_policy().history);
        assert!(
            node.account_preferences(mesh_talk_core::node::SyncCategory::Appearance)
                .is_empty()
        );
        drop(guard);
        assert_eq!(fixture.sync_documents(), before);
    }

    fn privacy_requests(account: &str) -> [(&'static str, serde_json::Value); 7] {
        [
            ("get_privacy", serde_json::json!({"owner":"alice"})),
            (
                "get_account_binding_changes",
                serde_json::json!({"owner":"alice","account":account}),
            ),
            (
                "accept_account_binding_change",
                serde_json::json!({"owner":"alice","change":{
                    "device_id":"a".repeat(32), "previous_account_id":"b".repeat(32), "current_account_id":account
                }}),
            ),
            (
                "set_invisible",
                serde_json::json!({"owner":"alice","invisible":true}),
            ),
            (
                "set_privacy_allowed",
                serde_json::json!({"owner":"alice","account":account,"allowed":true}),
            ),
            (
                "set_personal_privacy",
                serde_json::json!({"owner":"alice","account":account,"enabled":true}),
            ),
            (
                "initiate_privacy_contact",
                serde_json::json!({"owner":"alice","account":account}),
            ),
        ]
    }

    fn privacy_documents(fixture: &Fixture, owner: &str) -> [Vec<u8>; 3] {
        ["privacy.policy", "peer-proofs", "peer-routes"].map(|name| {
            std::fs::read(fixture.root.path().join("accounts").join(owner).join(name)).unwrap()
        })
    }

    #[test]
    fn registered_privacy_commands_reject_app_lock_and_stale_installation_without_writes() {
        use tauri::Manager;
        for locked in [true, false] {
            let fixture = Fixture::new();
            let account = fixture.offline_peer();
            fixture
                .node
                .0
                .blocking_write()
                .as_ref()
                .unwrap()
                .handle()
                .cached_peer_snapshot()
                .unwrap();
            let before = privacy_documents(&fixture, "alice");
            if locked {
                crate::app_lock::lock_app(
                    fixture.webview.state::<AppState>(),
                    fixture.webview.state::<crate::app_lock::AppLock>(),
                )
                .unwrap();
            } else {
                fixture.node.next_lifecycle_ticket();
            }
            for (command, body) in privacy_requests(&account) {
                assert!(
                    fixture.invoke(command, body).is_err(),
                    "{command} accepted locked={locked}"
                );
                assert_eq!(
                    privacy_documents(&fixture, "alice"),
                    before,
                    "{command} wrote locked={locked}"
                );
            }
        }
    }

    #[test]
    fn registered_privacy_commands_queued_before_same_owner_generation_change_do_not_write() {
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        fixture
            .node
            .0
            .blocking_write()
            .as_ref()
            .unwrap()
            .handle()
            .cached_peer_snapshot()
            .unwrap();
        let before = privacy_documents(&fixture, "alice");
        for (command, body) in privacy_requests(&account) {
            let (entered, captured) = std::sync::mpsc::channel();
            *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered);
            let lifecycle = fixture.node.0.blocking_write();
            let webview = fixture.webview.clone();
            let pending = std::thread::spawn(move || invoke(&webview, command, body));
            captured
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            fixture
                .app_state
                .session()
                .set("replacement".into(), user("alice"), "pw".into());
            drop(lifecycle);
            assert!(
                pending.join().unwrap().is_err(),
                "{command} accepted old generation"
            );
            assert_eq!(
                privacy_documents(&fixture, "alice"),
                before,
                "{command} wrote old generation"
            );
            *fixture.app_state.owner_command_captured.lock().unwrap() = None;
        }
    }

    #[test]
    fn registered_privacy_mutations_reject_logout_while_waiting_for_policy_gate() {
        for command in [
            "set_invisible",
            "set_privacy_allowed",
            "set_personal_privacy",
            "initiate_privacy_contact",
        ] {
            registered_logout_during_local_grant_wait(command);
        }
    }

    fn registered_logout_during_local_grant_wait(command: &'static str) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        // Keep only one deliberately blocked legacy callback on Tauri's shared
        // IPC pool, leaving registered logout runnable while the gate is held.
        // Ordinary tests and product work remain concurrent.
        static GRANT_WAIT_PROBES: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _probe = GRANT_WAIT_PROBES.lock().unwrap();
        let fixture = Fixture::create(true);
        let lease = fixture.app_state.session().capture().unwrap();
        let owner = lease.owner().to_owned();
        let account = fixture.offline_peer();
        let node = fixture.node.0.blocking_write().as_ref().unwrap().handle();
        node.cached_peer_snapshot().unwrap();
        let directory = fixture.root.path().join("accounts").join(&owner);
        let metadata = || {
            ["privacy.policy", "peer-proofs", "peer-routes"]
                .map(|name| std::fs::read(directory.join(name)).unwrap())
        };
        let before = metadata();
        let policy = node.privacy_snapshot();
        // This fresh fixture has accepted no non-profile work. Inspect signed
        // event IDs through the supported archive boundary after logout has
        // retired runtime producers, while retaining this Node's profile lease.
        let event_ids = || {
            use mesh_talk_core::recovery::{
                archive,
                key::RecoveryKey,
                snapshot::{SnapshotRecordV1, read_snapshot},
            };
            let key = RecoveryKey::generate();
            let mut encrypted = Vec::new();
            node.write_encrypted_recovery_archive(&mut encrypted, &key, 0)
                .unwrap();
            let mut plaintext = Vec::new();
            archive::read_archive(encrypted.as_slice(), &mut plaintext, key.as_bytes()).unwrap();
            let mut profiles = 0;
            let mut other = std::collections::BTreeSet::new();
            read_snapshot(plaintext.as_slice(), |record| {
                if let SnapshotRecordV1::SignedEvent { event } = record {
                    if event.kind == mesh_talk_core::eventlog::EventKind::Profile {
                        profiles += 1;
                    } else {
                        other.insert(event.id);
                    }
                }
                Ok(())
            })
            .unwrap();
            (other, profiles)
        };
        let work = || {
            [
                "sent.log",
                "ratchet.sessions",
                "received_files.log",
                "delivery-transactions.log",
                "delivery-outbox.log",
            ]
            .map(|name| match std::fs::read(directory.join(name)) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => panic!("producer snapshot read failed: {error}"),
            })
        };
        let before_work = work();
        let path = fixture.root.path().join("unstaged.txt");
        std::fs::write(&path, b"owner already lost before local grant").unwrap();
        let staged = Arc::new(AtomicUsize::new(0));
        let produced = staged.clone();
        *fixture.app_state.owner_file_progress_hook.lock().unwrap() = Some(Box::new(move || {
            produced.fetch_add(1, Ordering::SeqCst);
        }));
        // Public legacy authorization owns the actual serialized privacy gate.
        // Its own mutation is rejected when released, isolating the enqueue producer.
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder_node = node.clone();
        let holder_account = account.clone();
        let holder = std::thread::spawn(move || {
            tauri::async_runtime::block_on(holder_node.set_allowed_if(
                &holder_account,
                false,
                move || {
                    held_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "test gate holder performs no mutation",
                    ))
                },
            ))
        });
        held_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
        let body = match command {
            "set_invisible" => serde_json::json!({"owner":owner,"invisible":true}),
            "set_privacy_allowed" => {
                serde_json::json!({"owner":owner,"account":account,"allowed":true})
            }
            "set_personal_privacy" => {
                serde_json::json!({"owner":owner,"account":account,"enabled":true})
            }
            "initiate_privacy_contact" => serde_json::json!({"owner":owner,"account":account}),
            "send_file_to_account" => {
                serde_json::json!({"account":account,"path":path,"media":false})
            }
            "send_to_account" => {
                serde_json::json!({"account":account,"text":"pending grant","replyTo":null})
            }
            "send_sticker" => {
                serde_json::json!({"convId":account,"stickerId":"wave","fallback":"hello","isChannel":false})
            }
            "owner_enqueue_text" => {
                serde_json::json!({"owner":owner,"account":account,"text":"pending grant","replyTo":null})
            }
            "owner_enqueue_sticker" => {
                serde_json::json!({"owner":owner,"account":account,"stickerId":"wave","fallback":"hello"})
            }
            "owner_enqueue_file" => {
                serde_json::json!({"owner":owner,"account":account,"path":path,"media":false})
            }
            _ => unreachable!(),
        };
        let webview = fixture.webview.clone();
        let pending = std::thread::spawn(move || invoke(&webview, command, body));
        let wait_phase = |phase| loop {
            match entered_rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(actual) if actual == phase => return true,
                Ok(_) => continue,
                Err(_) => return false,
            }
        };
        let privacy = matches!(
            command,
            "set_invisible"
                | "set_privacy_allowed"
                | "set_personal_privacy"
                | "initiate_privacy_contact"
        );
        let authorized = wait_phase(if privacy {
            "owner-entry"
        } else {
            "owner-authorized"
        });
        if privacy {
            // Capture precedes the runtime mutex. Wait until the detached IPC
            // owns that mutex and is queued behind the actual core policy gate.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while fixture.node.0.try_write().is_ok() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "privacy never retained lifecycle"
                );
                std::thread::yield_now();
            }
        }
        let webview = fixture.webview.clone();
        let logout = std::thread::spawn(move || invoke(&webview, "logout", serde_json::json!({})));
        let published = wait_phase("logout-published");
        let logged_out = fixture.app_state.session().get().is_none();
        // Real registered logout publication above; direct authenticated re-publication
        // below models the same host UUID's replacement generation, not runtime startup.
        let (_, _, replacement) = fixture
            .app_state
            .auth_service()
            .login_session("alice".into(), "password-owner".into())
            .unwrap();
        let replaced = replacement.owner() == owner && replacement != lease;
        release_tx.send(()).unwrap();
        let holder_result = holder.join().unwrap();
        let result = pending.join().unwrap();
        let logout_result = logout.join().unwrap();
        *fixture.app_state.owner_command_captured.lock().unwrap() = None;
        let metadata_unchanged = metadata() == before;
        let policy_unchanged = node.privacy_snapshot() == policy;
        let (after_log, after_profiles) = event_ids();
        let non_profile_log_unchanged = after_log.is_empty();
        let staged = staged.load(Ordering::SeqCst);
        let history_empty = node.account_history(&account, 10).unwrap().is_empty();
        let work_unchanged = work() == before_work;
        drop(node);
        // The registered logout child has completed its real retirement barrier.
        // Reopen exactly the same owner profile; no late producer may repair/hide state.
        let reopened = tauri::async_runtime::block_on(mesh_talk_core::node::NodeRuntime::start(
            fixture.root.path(),
            &owner,
            "Alice",
            "password-owner",
            fixture.discovery_port,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        ))
        .unwrap();
        let reopened_policy = reopened.handle().privacy_snapshot();
        let reopened_empty = reopened.account_history(&account, 10).unwrap().is_empty();
        tauri::async_runtime::block_on(reopened.stop());
        eprintln!(
            "{command}: initial_authorized={authorized}, logout_published={published}, same_uuid_replaced={replaced}, metadata_unchanged={metadata_unchanged}, policy_unchanged={policy_unchanged}, staged_callbacks={staged}, non_profile_log_unchanged={non_profile_log_unchanged}, profiles_after={after_profiles}"
        );
        assert!(authorized && published && logged_out && replaced);
        assert_eq!(
            holder_result.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(logout_result.unwrap(), serde_json::json!({"success":true}));
        let error = result.unwrap_err();
        if privacy {
            assert_eq!(error, serde_json::json!("Could not update network privacy"));
        } else {
            assert_eq!(error["kind"], "authorization");
        }
        assert!(history_empty);
        assert!(reopened_empty && reopened_policy == policy);
        assert!(
            work_unchanged,
            "rejected owner command must not append local message/file work"
        );
        assert!(
            metadata_unchanged && policy_unchanged,
            "rejected registered {command} must not persist a grant after logout publication"
        );
        assert_eq!(staged, 0);
        assert!(non_profile_log_unchanged);
    }

    #[test]
    fn registered_legacy_file_logout_while_grant_waits_rejects_without_side_effects() {
        registered_logout_during_local_grant_wait("send_file_to_account");
    }

    #[test]
    fn registered_legacy_text_logout_while_grant_waits_rejects_without_side_effects() {
        registered_logout_during_local_grant_wait("send_to_account");
    }
    #[test]
    fn registered_legacy_sticker_logout_while_grant_waits_rejects_without_side_effects() {
        registered_logout_during_local_grant_wait("send_sticker");
    }

    #[test]
    fn registered_logout_while_grant_waits_rejects_text_without_permission_side_effects() {
        registered_logout_during_local_grant_wait("owner_enqueue_text");
    }
    #[test]
    fn registered_logout_while_grant_waits_rejects_sticker_without_permission_side_effects() {
        registered_logout_during_local_grant_wait("owner_enqueue_sticker");
    }
    #[test]
    fn registered_logout_while_grant_waits_rejects_file_without_permission_or_staging() {
        registered_logout_during_local_grant_wait("owner_enqueue_file");
    }

    #[test]
    fn cancelled_host_file_request_retains_lifecycle_guard_until_actual_staging_finishes() {
        use tauri::Manager;
        let fixture = Fixture::new();
        let account = fixture.offline_peer();
        let path = fixture.root.path().join("cancel-stage.txt");
        std::fs::write(&path, b"real file chunk before pause").unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = std::sync::Mutex::new(release_rx);
        *fixture.app_state.owner_file_progress_hook.lock().unwrap() = Some(Box::new(move || {
            entered_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv().unwrap();
        }));
        let handle = fixture.webview.app_handle().clone();
        let target = account.clone();
        let request = tauri::async_runtime::spawn(async move {
            super::owner_enqueue_file(
                "alice".into(),
                target,
                path.to_string_lossy().into_owned(),
                false,
                None,
                None,
                None,
                None,
                handle.clone(),
                handle.state::<AppState>(),
                handle.state::<NodeState>(),
            )
            .await
        });
        tauri::async_runtime::block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
                .await
                .unwrap()
                .unwrap();
            // This gate is the real core progress callback after an actual chunk
            // append, inside the blocking stage writer; no mocked writer task.
            request.abort();
            assert!(request.await.is_err());
            assert!(
                fixture.node.0.try_write().is_err(),
                "dropping IPC must not detach the file writer from lifecycle admission"
            );
            fixture.app_state.session().clear();
            fixture
                .app_state
                .session()
                .set("new".into(), user("bob"), "pw".into());
            release_tx.send(()).unwrap();
            let mut guard = fixture.node.0.write().await;
            let old = guard.take().unwrap();
            assert!(
                old.account_history(&account, 10).unwrap().is_empty(),
                "changed owner must reject the staged card before WAL acceptance"
            );
            drop(guard);
            old.stop().await;
            let replacement = mesh_talk_core::node::NodeRuntime::start(
                fixture.root.path(),
                "bob",
                "Bob",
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
            *fixture.node.0.write().await = Some(replacement);
        });
        let identity = fixture
            .invoke("owner_node_identity", serde_json::json!({"owner":"bob"}))
            .unwrap();
        assert_eq!(identity["owner"], "bob");
    }

    #[test]
    fn device_profile_commit_requires_original_unlocked_startup_account() {
        use crate::{chat_commands::RuntimeAuthority, device_profile::DeviceProfile};
        use tauri::Manager;
        let fixture = Fixture::new();
        let account = "a".repeat(32);
        let capture =
            || DeviceProfile::capture(&fixture.app_state, &fixture.node, "alice", account.clone());
        let lease = fixture.app_state.session().capture().unwrap();
        let start = || {
            RuntimeAuthority::request(
                fixture.app_state.session().clone(),
                lease.clone(),
                fixture.node.clone(),
            )
            .unwrap()
        };
        let identify = |authority: &RuntimeAuthority| {
            authority
                .observe_identity(mesh_talk_core::node::RuntimeIdentity {
                    account_id: account.clone(),
                    device_id: "device".into(),
                })
                .unwrap()
        };
        let first = start();
        assert!(capture().is_err());
        identify(&first);
        assert!(
            DeviceProfile::capture(&fixture.app_state, &fixture.node, "alice", "b".repeat(32))
                .is_err()
        );
        let before_lock = capture().unwrap();
        let handle = fixture.webview.app_handle();
        crate::app_lock::lock_app(handle.state(), handle.state()).unwrap();
        assert!(capture().is_err());
        fixture.app_state.app_lock().clear();
        assert!(
            before_lock
                .with_current::<()>(|| panic!("retired lock admitted commit"))
                .is_err()
        );
        let before_restart = capture().unwrap();
        let second = start();
        identify(&second);
        assert!(
            before_restart
                .with_current::<()>(|| panic!("retired startup admitted commit"))
                .is_err()
        );
        let current = capture().unwrap();
        current.with_current(|| Ok(())).unwrap();
        fixture.app_state.session().clear();
        assert!(
            current
                .with_current::<()>(|| panic!("signed out session admitted commit"))
                .is_err()
        );
    }

    #[test]
    fn registered_startup_identity_is_ids_only_and_denies_locked_or_replaced_sessions() {
        use tauri::Manager;
        let fixture = Fixture::new();
        let lease = fixture.app_state.session().capture().unwrap();
        let authority = crate::chat_commands::RuntimeAuthority::request(
            fixture.app_state.session().clone(),
            lease,
            fixture.node.clone(),
        )
        .unwrap();
        let lifetime = authority.observation_lifetime();
        let pending = fixture
            .invoke(
                "owner_startup_identity",
                serde_json::json!({"owner":"alice"}),
            )
            .unwrap();
        assert_eq!(pending["phase"], "pending");
        assert!(pending.get("account_id").is_none());
        authority
            .observe_identity(mesh_talk_core::node::RuntimeIdentity {
                account_id: "observed-account".into(),
                device_id: "observed-device".into(),
            })
            .unwrap();
        let identity = fixture
            .invoke(
                "owner_startup_identity",
                serde_json::json!({"owner":"alice"}),
            )
            .unwrap();
        assert_eq!(
            identity,
            serde_json::json!({
                "owner":"alice", "startup_id":pending["startup_id"], "phase":"identity",
                "account_id":"observed-account", "device_id":"observed-device",
            })
        );
        assert!(
            fixture
                .invoke("owner_startup_identity", serde_json::json!({"owner":"bob"}))
                .is_err()
        );
        assert!(
            fixture
                .invoke("owner_node_identity", serde_json::json!({"owner":"alice"}))
                .is_err()
        );
        let handle = fixture.webview.app_handle();
        crate::app_lock::lock_app(handle.state(), handle.state()).unwrap();
        assert!(
            fixture
                .invoke(
                    "owner_startup_identity",
                    serde_json::json!({"owner":"alice"})
                )
                .is_err()
        );
        fixture.app_state.app_lock().clear();
        drop(lifetime);
        let failed = fixture
            .invoke(
                "owner_startup_identity",
                serde_json::json!({"owner":"alice"}),
            )
            .unwrap();
        assert_eq!(
            failed,
            serde_json::json!({
                "owner":"alice", "startup_id":pending["startup_id"], "phase":"failed",
            })
        );
        fixture.app_state.session().clear();
        assert!(
            fixture
                .invoke(
                    "owner_startup_identity",
                    serde_json::json!({"owner":"alice"})
                )
                .is_err()
        );
    }

    #[test]
    fn registered_identity_query_returns_actual_matching_runtime_and_rejects_replacement_session() {
        let root = tempfile::tempdir().unwrap();
        let app_state = AppState::new(AuthService::new(Arc::new(IdentityManager::new(
            FileManager::new(root.path().to_owned()),
        ))));
        let node = NodeState::empty();
        let app = tauri::test::mock_builder()
            .manage(app_state.clone())
            .manage(node.clone())
            .invoke_handler(tauri::generate_handler![super::owner_node_identity])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let invoke = |owner: &str| {
            tauri::test::get_ipc_response(
                &webview,
                tauri::webview::InvokeRequest {
                    cmd: "owner_node_identity".into(),
                    callback: tauri::ipc::CallbackFn(0),
                    error: tauri::ipc::CallbackFn(1),
                    url: if cfg!(windows) {
                        "http://tauri.localhost"
                    } else {
                        "tauri://localhost"
                    }
                    .parse()
                    .unwrap(),
                    body: tauri::ipc::InvokeBody::Json(serde_json::json!({"owner": owner})),
                    headers: Default::default(),
                    invoke_key: tauri::test::INVOKE_KEY.into(),
                },
            )
            .map(|body| body.deserialize::<serde_json::Value>().unwrap())
        };
        app_state
            .session()
            .set("a".into(), user("alice"), "pw".into());
        tauri::async_runtime::block_on(async {
            let rt = mesh_talk_core::node::NodeRuntime::start(
                root.path(),
                "alice",
                "Alice",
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
            *node.0.write().await = Some(rt);
        });
        let identity = invoke("alice").expect(
            "owner-sensitive identity command is registered and returns the actual runtime",
        );
        assert_eq!(identity["owner"], "alice");
        assert_eq!(identity["history_revision"], 0);
        assert!(identity["device_id"].as_str().unwrap().len() == 32);
        app_state
            .session()
            .set("b".into(), user("bob"), "pw".into());
        assert!(invoke("alice").is_err());
        assert!(
            invoke("bob").is_err(),
            "Session B must never observe still-installed runtime A"
        );
        tauri::async_runtime::block_on(async {
            node.0.write().await.take().unwrap().stop().await;
        });
    }
    #[test]
    fn delivery_observation_is_optional_and_additive() {
        let base = super::MessageStatus {
            id: "message".into(),
            status: mesh_talk_core::node::DeliveryStatus::Awaiting,
            custody_at: None,
            timing: None,
            other_confirmations: vec![],
            observation: None,
            custody: None,
            file_progress: None,
        };
        assert_eq!(
            serde_json::to_value(&base).unwrap(),
            serde_json::json!({"id":"message", "status":"awaiting"})
        );
        let observed = super::MessageStatus {
            observation: Some(mesh_talk_core::node::DeliveryObservation {
                kind: mesh_talk_core::node::DeliveryObservationKind::RetryScheduled,
                age_ms: 42,
                reason: None,
            }),
            ..base
        };
        assert_eq!(
            serde_json::to_value(&observed).unwrap(),
            serde_json::json!({"id":"message", "status":"awaiting", "observation":{"kind":"retry_scheduled", "age_ms":42}})
        );
        let explained = super::MessageStatus {
            custody: Some(mesh_talk_core::node::DeliveryCustody::PostOffice),
            observation: Some(mesh_talk_core::node::DeliveryObservation {
                kind: mesh_talk_core::node::DeliveryObservationKind::RetryScheduled,
                age_ms: 42,
                reason: Some(mesh_talk_core::node::DeliveryRecoveryReason::NoKnownRoute),
            }),
            ..observed
        };
        assert_eq!(
            serde_json::to_value(&explained).unwrap()["custody"],
            "post_office"
        );
        assert_eq!(
            serde_json::to_value(&explained).unwrap()["observation"]["reason"],
            "no_known_route"
        );
    }
}
