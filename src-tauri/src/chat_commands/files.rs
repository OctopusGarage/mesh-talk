use super::{NodeState, parse_channel_id, parse_event_id};
use crate::{commands::CommandError, runtime_admission::RuntimeAdmission, state::AppState};
use mesh_talk_core::node::{
    ManualExportDestination::{Directory, SelectedFile},
    ManualExportSource::Attachment,
};
use tauri::Manager;

/// Inspect only the selected source header before an optimistic image is published.
#[tauri::command]
pub async fn local_image_dimensions(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    path: String,
) -> Result<Option<[u32; 2]>, CommandError> {
    static QUEUE: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(16)));
    static READ: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(1)));
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let revision = app.app_lock().authorization_revision()?;
    media_preview_query(
        admission,
        revision,
        std::time::Instant::now() + std::time::Duration::from_secs(5),
        QUEUE.clone(),
        READ.clone(),
        move |_| {
            Ok(mesh_talk_core::node::Node::local_image_dimensions(
                std::path::Path::new(&path),
            ))
        },
    )
    .await
}

fn file_kind(media: bool) -> mesh_talk_core::file::FileKind {
    if media {
        mesh_talk_core::file::FileKind::Media
    } else {
        mesh_talk_core::file::FileKind::File
    }
}

/// Session-local installed artwork can satisfy an independently authenticated sticker offer.
#[tauri::command]
pub async fn register_sticker_source(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    account: String,
    name: String,
    bytes: Vec<u8>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    if bytes.len() > mesh_talk_core::file::sticker::MAX_STICKER_BYTES {
        return Err(CommandError::Validation("sticker source too large".into()));
    }
    admission
        .blocking(move |runtime, _| {
            let node = runtime.handle();
            if node.account_id() != account {
                return Err(CommandError::Authorization(
                    "runtime account mismatch".into(),
                ));
            }
            node.register_sticker_source(&name, &bytes)
                .map_err(CommandError::from)
        })
        .await
}

#[derive(Debug, serde::Serialize)]
pub struct PendingStickerSource {
    checksum: String,
    file_conv: String,
    name: String,
    mime: String,
    size: u64,
}

#[derive(Debug, serde::Serialize)]
pub struct PendingStickerSourcesPage {
    items: Vec<PendingStickerSource>,
    next_cursor: Option<String>,
}

/// Read existing download demand without claiming or scheduling any work.
#[tauri::command]
pub async fn pending_sticker_sources(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    account: String,
    after_file: Option<String>,
    limit: Option<usize>,
) -> Result<PendingStickerSourcesPage, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let limit = limit.unwrap_or(32);
    if limit == 0 || limit > mesh_talk_core::node::Node::MAX_STICKER_DEMAND_ROWS {
        return Err(CommandError::Validation(
            "invalid sticker demand limit".into(),
        ));
    }
    let after = after_file
        .as_deref()
        .map(|value| {
            if value.len() != 64 {
                return Err(CommandError::Validation(
                    "invalid sticker demand cursor".into(),
                ));
            }
            parse_channel_id(value)
        })
        .transpose()?;
    admission
        .blocking(move |runtime, _| {
            let node = runtime.handle();
            if node.account_id() != account {
                return Err(CommandError::Authorization(
                    "runtime account mismatch".into(),
                ));
            }
            let (items, next) = node.pending_sticker_sources(after, limit)?;
            Ok(PendingStickerSourcesPage {
                items: items
                    .into_iter()
                    .map(|media| PendingStickerSource {
                        checksum: hex::encode(media.v2.checksum),
                        file_conv: hex::encode(media.v2.file_conv.as_bytes()),
                        name: media.v2.name,
                        mime: media.v2.mime,
                        size: media.v2.size,
                    })
                    .collect(),
                next_cursor: next.map(|file| hex::encode(file.as_bytes())),
            })
        })
        .await
}

#[derive(serde::Serialize)]
pub struct FileStatus {
    file_conv: String,
    done: u32,
    total: u32,
    ready: bool,
    consent: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transfer_mode: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    short_custody_deadline_ms: Option<u64>,
    short_custody_elapsed: bool,
    custody_confirmed: bool,
    group_custody_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    relay_notice: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    receive_space_shortfall: Option<u64>,
}

#[derive(serde::Serialize)]
pub struct GroupAttachmentReceiptPage {
    entries: Vec<GroupAttachmentReceipt>,
    next_cursor: Option<String>,
}

#[derive(serde::Serialize)]
struct GroupAttachmentReceipt {
    device_id: String,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<mesh_talk_core::node::FileProgress>,
}

#[tauri::command]
pub async fn group_attachment_receipts(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    file_conv: String,
    manifest: String,
    cursor: Option<String>,
    direct: Option<bool>,
) -> Result<GroupAttachmentReceiptPage, CommandError> {
    use mesh_talk_core::node::ReceiveDecision;
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    if file_conv.len() != 64
        || manifest.len() != 64
        || cursor.as_ref().is_some_and(|cursor| cursor.len() != 64)
    {
        return Err(CommandError::Validation(
            "invalid attachment receipt selection".into(),
        ));
    }
    let file = parse_channel_id(&file_conv)?;
    let manifest = parse_event_id(&manifest)?;
    let after = cursor
        .as_deref()
        .map(|cursor| parse_event_id(cursor).map(|id| *id.as_bytes()))
        .transpose()?;
    static QUERIES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let node = runtime.handle();
                let page = if direct.unwrap_or(false) {
                    node.private_attachment_receipts(file, manifest, after)?
                } else if let Ok(_permit) = QUERIES.try_acquire() {
                    node.refresh_group_attachment_receipts(file, manifest, after, || {
                        admission.checked(runtime, || Ok(())).is_ok()
                    })
                    .await?
                } else {
                    node.group_attachment_receipts(file, manifest, after)?
                };
                admission.checked(runtime, || {
                    Ok(GroupAttachmentReceiptPage {
                        entries: page
                            .entries
                            .into_iter()
                            .map(|entry| GroupAttachmentReceipt {
                                device_id: entry.device_id,
                                state: match entry.decision {
                                    ReceiveDecision::Pending => "pending",
                                    ReceiveDecision::Accepted if entry.completed => "completed",
                                    ReceiveDecision::Accepted => "accepted",
                                    ReceiveDecision::Declined => "declined",
                                },
                                progress: entry.progress,
                            })
                            .collect(),
                        next_cursor: page.next.map(hex::encode),
                    })
                })
            })
        })
        .await
}

/// One bounded snapshot for all visible attachments. The recipient's background chunk
/// sync does not emit IPC progress events, so the UI polls this cheap metadata endpoint.
#[tauri::command]
pub async fn file_statuses(
    state: tauri::State<'_, NodeState>,
    file_convs: Vec<String>,
) -> Result<Vec<FileStatus>, CommandError> {
    if file_convs.len() > 500 {
        return Err(CommandError::Validation("too many file statuses".into()));
    }
    let ids = file_convs
        .into_iter()
        .map(|file_conv| parse_channel_id(&file_conv).map(|id| (file_conv, id)))
        .collect::<Result<Vec<_>, _>>()?;
    let node = state.node_handle().await?;
    let available = std::cell::OnceCell::new();
    ids.into_iter()
        .map(|(file_conv, id)| {
            let status = node.attachment_card_status(id)?;
            let consent = node.attachment_consent_status(id)?;
            let receive_space_shortfall = status
                .as_ref()
                .filter(|s| {
                    s.receive_bytes_needed > 0
                        && matches!(
                            consent,
                            Some(
                                mesh_talk_core::node::ReceiveDecision::Accepted
                                    | mesh_talk_core::node::ReceiveDecision::Pending
                            )
                        )
                })
                .and_then(|s| {
                    available
                        .get_or_init(|| node.attachment_volume_available().ok())
                        .and_then(|free| s.receive_bytes_needed.checked_sub(free))
                        .filter(|bytes| *bytes > 0)
                });
            Ok(FileStatus {
                receive_space_shortfall,
                file_conv,
                done: status.as_ref().map_or(0, |s| s.progress.done),
                total: status.as_ref().map_or(0, |s| s.progress.total),
                transfer_mode: status
                    .as_ref()
                    .map(|s| super::models::attachment_wire_mode(s.transfer_mode)),
                short_custody_deadline_ms: status
                    .as_ref()
                    .and_then(|s| s.short_custody_deadline_ms),
                short_custody_elapsed: status.as_ref().is_some_and(|s| s.short_custody_elapsed),
                custody_confirmed: status.as_ref().is_some_and(|s| s.custody_confirmed),
                group_custody_pending: status.as_ref().is_some_and(|s| s.group_custody_pending),
                relay_notice: status.as_ref().and_then(|s| s.relay_notice).map(
                    |notice| match notice {
                        mesh_talk_core::node::AttachmentRelayNotice::CapacityUnavailable => {
                            "capacityUnavailable"
                        }
                        mesh_talk_core::node::AttachmentRelayNotice::ShortCustodyUnsupported => {
                            "shortCustodyUnsupported"
                        }
                        mesh_talk_core::node::AttachmentRelayNotice::PlainCustodyUnavailable => {
                            "plainCustodyUnavailable"
                        }
                    },
                ),
                ready: status.is_some_and(|s| s.ready)
                    && !matches!(
                        consent,
                        Some(
                            mesh_talk_core::node::ReceiveDecision::Pending
                                | mesh_talk_core::node::ReceiveDecision::Declined
                        )
                    ),
                consent: consent.map(|status| match status {
                    mesh_talk_core::node::ReceiveDecision::Pending => "pending",
                    mesh_talk_core::node::ReceiveDecision::Accepted => "accepted",
                    mesh_talk_core::node::ReceiveDecision::Declined => "declined",
                }),
            })
        })
        .collect::<Result<Vec<_>, CommandError>>()
}

#[tauri::command]
pub async fn media_migration_warning(
    state: tauri::State<'_, NodeState>,
) -> Result<bool, CommandError> {
    Ok(state.node_handle().await?.media_migration_warning())
}

#[derive(serde::Serialize)]
pub struct AttachmentReceivePolicy {
    global_auto: bool,
    video_auto: bool,
    contact_auto: Option<bool>,
    group_auto: Option<bool>,
    max_mib: Option<u32>,
}

#[tauri::command]
pub async fn attachment_receive_policy(
    state: tauri::State<'_, NodeState>,
    account: Option<String>,
    group: Option<String>,
) -> Result<AttachmentReceivePolicy, CommandError> {
    if account.is_some() && group.is_some() {
        return Err(CommandError::Validation(
            "choose one attachment policy scope".into(),
        ));
    }
    let group = group.as_deref().map(parse_channel_id).transpose()?;
    let node = state.node_handle().await?;
    Ok(AttachmentReceivePolicy {
        global_auto: node.attachment_global_auto()?,
        group_auto: group
            .map(|id| node.attachment_group_auto(id))
            .transpose()?
            .flatten(),
        max_mib: node.attachment_auto_limit()?,
        video_auto: node.video_auto()?,
        contact_auto: account
            .as_deref()
            .map(|id| node.attachment_contact_auto(id))
            .transpose()?
            .flatten(),
    })
}

#[tauri::command]
pub async fn set_attachment_global_auto(
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    auto: bool,
    video: Option<bool>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&session, &state)?;
    admission
        .with_runtime(move |runtime| {
            if video == Some(true) {
                runtime.handle().set_video_auto(auto)
            } else {
                runtime.handle().set_attachment_global_auto(auto)
            }
            .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn set_attachment_contact_auto(
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    account: String,
    auto: Option<bool>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&session, &state)?;
    admission
        .with_runtime(move |runtime| {
            runtime
                .handle()
                .set_attachment_contact_auto(&account, auto)
                .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn set_attachment_group_auto(
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    group: String,
    auto: Option<bool>,
) -> Result<(), CommandError> {
    let id = parse_channel_id(&group)?;
    let admission = RuntimeAdmission::capture_current(&session, &state)?;
    admission
        .with_runtime(move |runtime| {
            runtime
                .handle()
                .set_attachment_group_auto(id, auto)
                .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn set_attachment_auto_limit(
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    mib: Option<u32>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&session, &state)?;
    admission
        .with_runtime(move |runtime| {
            runtime
                .handle()
                .set_attachment_auto_limit(mib)
                .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn decide_attachment(
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    file_conv: String,
    accept: bool,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&session, &state)?;
    admission
        .with_runtime(move |runtime| {
            let id = parse_channel_id(&file_conv)?;
            runtime
                .handle()
                .decide_attachment(id, accept)
                .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn send_file_dm<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    recipient: String,
    path: String,
    media: bool,
) -> Result<String, CommandError> {
    let result = async {
        let admission = RuntimeAdmission::capture_current(&session, &state)?;
        admission
            .detached(move |runtime, admission| {
                Box::pin(async move {
                    let node = runtime.handle();
                    // The legacy DM command has no optimistic message key; retain its recipient key.
                    let mut prog = crate::events::ProgressThrottle::new(
                        app.clone(),
                        recipient.clone(),
                        "prepare",
                    );
                    let result = node
                        .send_file_dm_progress_if(
                            &recipient,
                            std::path::Path::new(&path),
                            file_kind(media),
                            move |p| prog.emit(p.done, p.total),
                            |commit| admission.authorize_accept(runtime, commit),
                        )
                        .await;
                    cleanup_pasted_file(&app, &path);
                    let id = result.map_err(CommandError::from)?;
                    Ok(hex::encode(id.as_bytes()))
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
pub async fn send_file_to_account<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    account: String,
    path: String,
    media: bool,
) -> Result<String, CommandError> {
    let result = async {
        let admission = match RuntimeAdmission::capture_current(&session, &state) {
            Ok(admission) => admission,
            Err(error) => {
                cleanup_pasted_file(&app, &path);
                return Err(error);
            }
        };
        let mut prog =
            crate::events::ProgressThrottle::new(app.clone(), account.clone(), "prepare");
        let cleanup_app = app.clone();
        let cleanup_path = path.clone();
        let result = admission
            .detached(move |runtime, admission| {
                Box::pin(async move {
                    let result = runtime
                        .handle()
                        .send_file_to_account_progress_if(
                            &account,
                            std::path::Path::new(&path),
                            file_kind(media),
                            move |p| prog.emit(p.done, p.total),
                            |accept| admission.authorize_accept(runtime, accept),
                        )
                        .await;
                    cleanup_pasted_file(&cleanup_app, &path);
                    result
                        .map(|id| hex::encode(id.as_bytes()))
                        .map_err(CommandError::from)
                })
            })
            .await;
        // Also cover refusal before the detached operation obtains a runtime.
        if result.is_err() {
            cleanup_pasted_file(&app, &cleanup_path);
        }
        result
    }
    .await;
    if result.is_err() {
        mesh_talk_core::transport::diagnostics::note_send_request_error();
    }
    result
}

#[tauri::command]
pub async fn send_file_channel<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    channel_id: String,
    path: String,
    media: bool,
    progress_key: Option<String>,
    expires_at_ms: Option<u64>,
) -> Result<String, CommandError> {
    let result = async {
        let admission = RuntimeAdmission::capture_current(&session, &state)?;
        admission
            .detached(move |runtime, admission| {
                Box::pin(async move {
                    let id = parse_channel_id(&channel_id)?;
                    let node = runtime.handle();
                    let mut prog = crate::events::ProgressThrottle::new(
                        app.clone(),
                        progress_key.unwrap_or_else(|| channel_id.clone()),
                        "prepare",
                    );
                    let result = node
                        .send_file_channel_progress_expiring_if(
                            id,
                            std::path::Path::new(&path),
                            file_kind(media),
                            move |p| prog.emit(p.done, p.total),
                            expires_at_ms,
                            |commit| admission.authorize_accept(runtime, commit),
                        )
                        .await;
                    cleanup_pasted_file(&app, &path);
                    let file_conv = result.map_err(CommandError::from)?;
                    Ok(hex::encode(file_conv.as_bytes()))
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
pub async fn save_file<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    file_conv: String,
    dest: String,
    open_video: Option<bool>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture_current(&session, &state)?;
    let revision = session.app_lock().authorization_revision()?;
    let id = parse_channel_id(&file_conv)?;
    let mut prog = crate::events::ProgressThrottle::new(app, file_conv, "save");
    let saved = super::downloads::save_manual_export(
        admission.clone(),
        Attachment(id),
        SelectedFile(std::path::Path::new(&dest)),
        move |p| prog.emit(p.done, p.total),
    )
    .await?;
    if open_video == Some(true) {
        admission
            .blocking_at_commit(move |runtime, admission, _| {
                let path = std::path::Path::new(&saved);
                validate_video_export(path)?;
                let url = tauri::Url::from_file_path(path)
                    .map_err(|_| CommandError::Validation("invalid video path".into()))?;
                admission.checked_at_lock_revision(runtime, revision, || {
                    tauri_plugin_opener::open_url(url.as_str(), None::<&str>)
                        .map_err(|e| CommandError::Service(format!("open video: {e}")))
                })
            })
            .await?;
    }
    Ok(())
}

/// Only dispatch a newly exported regular video with a matching container header.
fn validate_video_export(path: &std::path::Path) -> Result<(), CommandError> {
    use std::io::Read;
    let invalid = || CommandError::Validation("invalid video export".into());
    if !path.is_absolute() || !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(invalid());
    }
    let mut header = [0; 12];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .map_err(|_| invalid())?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .ok_or_else(invalid)?
        .to_ascii_lowercase();
    let valid = match ext.as_str() {
        "mp4" | "m4v" => &header[4..8] == b"ftyp",
        "mov" => matches!(
            &header[4..8],
            b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free"
        ),
        "webm" => header.starts_with(b"\x1a\x45\xdf\xa3"),
        "ogv" => header.starts_with(b"OggS"),
        _ => false,
    };
    valid.then_some(()).ok_or_else(invalid)
}

/// Save a received file into a TRUSTED directory, deriving (and sanitizing) the
/// filename from the remote-supplied manifest name. The core strips directory
/// components, rejects traversal/absolute/drive prefixes, legalizes illegal chars, and
/// keeps the result inside `dir`, de-duplicating with a `name (N).ext` counter.
/// Returns the actual path written, so the UI can show where it landed.
/// The platform's standard Downloads folder — macOS `~/Downloads`, Windows the Downloads
/// known folder, Linux `XDG_DOWNLOAD_DIR` (from `~/.config/user-dirs.dirs`) falling back to
/// `~/Downloads` — resolved by Tauri's path API. This is the default save location when the
/// user hasn't chosen one. `None` only if no usable directory is resolvable at all.
#[tauri::command]
pub fn default_download_dir<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> Option<String> {
    use tauri::Manager;
    app.path()
        .download_dir()
        .ok()
        .or_else(|| crate::user_home_dir().map(|h| h.join("Downloads")))
        .map(|p| p.to_string_lossy().into_owned())
}

/// Open only the configured download folder (or the OS default) in the file manager.
/// The renderer cannot choose a different path for this command.
#[tauri::command]
pub async fn open_download_dir(
    app: tauri::AppHandle,
    app_state: tauri::State<'_, crate::state::AppState>,
    settings: tauri::State<'_, crate::settings::SettingsState>,
    owner: String,
) -> Result<(), CommandError> {
    let lease = app_state
        .session()
        .capture()
        .map_err(CommandError::Authorization)?;
    if lease.owner() != owner {
        return Err(CommandError::Authorization("session owner mismatch".into()));
    }
    let configured =
        crate::config_store::with_account_lease(&app_state, &lease, "settings.json", |_| {
            Ok(settings.get_for_owner(&owner)?.download_dir)
        })?;
    let revision = app_state.app_lock().authorization_revision()?;
    let dir = if configured.is_empty() {
        default_download_dir(app)
            .ok_or_else(|| CommandError::Validation("download folder unavailable".into()))?
    } else {
        configured
    };
    let state = app_state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let path = std::path::Path::new(&dir);
        if !path.is_dir() {
            return Err(CommandError::Validation(
                "download folder unavailable".into(),
            ));
        }
        // The path API repeats metadata() on Linux/Windows. A network folder
        // must not block session authority: dispatch the equivalent file URL
        // after validating the directory outside the guard.
        #[cfg(not(target_os = "windows"))]
        let url = tauri::Url::from_file_path(path)
            .map_err(|_| CommandError::Validation("invalid download folder".into()))?;
        let child =
            crate::config_store::with_account_lease(&state, &lease, "settings.json", |_| {
                state.app_lock().with_unchanged_revision(revision, || {
                    // ShellExecute may perform another metadata/DDE wait. Starting
                    // Explorer directly keeps only process creation inside authority.
                    #[cfg(target_os = "windows")]
                    {
                        crate::background_command::command("explorer.exe")
                            .arg(path)
                            .spawn()
                            .map(Some)
                            .map_err(|error| {
                                CommandError::Service(format!("open download folder: {error}"))
                            })
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        #[cfg(target_os = "macos")]
                        let opened = tauri_plugin_opener::open_url(url.as_str(), Some("Finder"));
                        #[cfg(not(target_os = "macos"))]
                        let opened = tauri_plugin_opener::open_url(url.as_str(), None::<&str>);
                        opened
                            .map(|()| None::<tokio::process::Child>)
                            .map_err(|error| {
                                CommandError::Service(format!("open download folder: {error}"))
                            })
                    }
                })
            })?;
        if let Some(mut child) = child {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
        Ok(())
    })
    .await
    .map_err(|e| CommandError::Internal(format!("download folder worker failed: {e}")))?
}

#[tauri::command]
pub async fn save_file_to_dir(
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    file_conv: String,
    dir: String,
    expected_owner: Option<String>,
    automatic_scope: Option<String>,
) -> Result<String, CommandError> {
    let id = parse_channel_id(&file_conv)?;
    if automatic_scope.is_some() && expected_owner.is_none() {
        return Err(CommandError::Authorization(
            "automatic download owner required".into(),
        ));
    }
    if let Some(owner) = expected_owner {
        return save_file_to_dir_for_owner(
            session.inner().clone(),
            state.inner().clone(),
            &owner,
            id,
            dir,
            automatic_scope,
        )
        .await;
    }
    let admission = RuntimeAdmission::capture_current(&session, &state)?;
    super::downloads::save_manual_export(
        admission,
        Attachment(id),
        Directory(std::path::Path::new(&dir)),
        |_| {},
    )
    .await
}

async fn save_file_to_dir_for_owner(
    app: AppState,
    state: NodeState,
    owner: &str,
    id: mesh_talk_core::eventlog::ConversationId,
    dir: String,
    automatic_scope: Option<String>,
) -> Result<String, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, owner)?;
    let Some(scope) = automatic_scope else {
        return super::downloads::save_manual_export(
            admission,
            Attachment(id),
            Directory(std::path::Path::new(&dir)),
            |_| {},
        )
        .await;
    };
    admission
        .blocking_at_commit(move |runtime, admission, revision| {
            if scope != super::downloads::scope(runtime) {
                return Err(CommandError::Authorization(
                    "download profile changed".into(),
                ));
            }
            let path = runtime.handle().save_automatic_download_if(
                admission.lease().owner(),
                id,
                std::path::Path::new(&dir),
                |commit| admission.authorize_at_lock_revision(runtime, revision, commit),
            )?;
            admission.checked_at_lock_revision(runtime, revision, || {
                Ok(path.to_string_lossy().into_owned())
            })
        })
        .await
}

/// Write raw bytes (e.g. an image pasted from the clipboard) to a temp file in the app
/// cache dir and return its path, so the caller can route it through the normal
/// file-send pipeline (which only takes a path). The name carries the given extension so
/// the received file is recognized as an image. Best-effort temp: it lives in the OS cache
/// dir and is overwritten on the next paste of the same name.
#[tauri::command]
pub async fn write_temp_file<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    bytes: Vec<u8>,
    ext: String,
    name: Option<String>,
) -> Result<String, CommandError> {
    let admission = RuntimeAdmission::capture_current(&session, &state)?;
    admission
        .blocking(move |_, _| {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let cache = app
                .path()
                .app_cache_dir()
                .map_err(|e| CommandError::Validation(format!("no cache dir: {e}")))?;
            let path = write_temp_file_in_cache(&cache, &bytes, &ext, name.as_deref(), ts)?;
            Ok(path.to_string_lossy().into_owned())
        })
        .await
}

// Keep camera video binary across the WebView boundary. Large JSON number
// arrays otherwise dwarf both the recording and the eventual cache file.
#[tauri::command]
pub async fn write_camera_video<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    request: tauri::ipc::Request<'_>,
) -> Result<String, CommandError> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err(CommandError::Validation("Expected video bytes".into()));
    };
    let ext = camera_video_extension(bytes)?;
    let name = request
        .headers()
        .get("x-video-name")
        .and_then(|value| value.to_str().ok())
        .filter(|name| {
            name.len() <= 48
                && name
                    .strip_prefix("video-")
                    .and_then(|s| s.split_once('.'))
                    .is_some_and(|(stamp, suffix)| {
                        (suffix == ext
                            || (suffix == "mov"
                                && ext == "mp4"
                                && bytes.get(8..12) == Some(b"qt  ")))
                            && stamp.parse::<u64>().is_ok()
                    })
        })
        .ok_or_else(|| CommandError::Validation("Invalid recording name".into()))?;
    write_temp_file(
        app,
        session,
        state,
        bytes.clone(),
        if name.ends_with(".mov") { "mov" } else { ext }.to_owned(),
        Some(name.to_owned()),
    )
    .await
}

fn camera_video_extension(bytes: &[u8]) -> Result<&'static str, CommandError> {
    if bytes.len() <= 48 * 1024 * 1024 {
        if bytes.get(4..8) == Some(b"ftyp") {
            return Ok("mp4");
        }
        if bytes.starts_with(b"\x1a\x45\xdf\xa3") {
            return Ok("webm");
        }
    }
    Err(CommandError::Validation(
        "Invalid or oversized recording".into(),
    ))
}

fn write_temp_file_in_cache(
    cache: &std::path::Path,
    bytes: &[u8],
    ext: &str,
    name: Option<&str>,
    ts: u128,
) -> Result<std::path::PathBuf, CommandError> {
    // Bound a pasted image to a sane size so a paste can't write an arbitrarily large temp
    // file (the file pipeline enforces its own hard limit on the subsequent send).
    const MAX_PASTE_BYTES: usize = 64 * 1024 * 1024;
    if bytes.len() > MAX_PASTE_BYTES {
        return Err(CommandError::Validation("pasted image too large".into()));
    }
    let basename = temp_file_basename(ext, name, ts);
    // A unique per-write subdir, so keeping a REAL filename can't collide with (or overwrite)
    // another in-flight send of a same-named file — the displayed name is the basename.
    let root = cache.join("pasted");
    std::fs::create_dir_all(&root).map_err(|e| CommandError::Validation(e.to_string()))?;
    if !std::fs::symlink_metadata(&root)
        .map_err(|e| CommandError::Validation(e.to_string()))?
        .file_type()
        .is_dir()
    {
        return Err(CommandError::Validation(
            "pasted cache is not a directory".into(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| CommandError::Validation(e.to_string()))?;
    }
    use std::io::Write;
    stage_media_file(&root, &basename, ts, |file| file.write_all(bytes))
        .map_err(|e| CommandError::Validation(e.to_string()))
}

// The caller cannot clean up a failed IPC write because it never gets a path.
// Retain this operation's private directory only after the writer succeeds.
fn stage_media_file(
    root: &std::path::Path,
    basename: &str,
    ts: u128,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<std::path::PathBuf> {
    let mut builder = tempfile::Builder::new();
    let prefix = format!("{ts}-");
    builder.prefix(&prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir_in(root)?;
    let path = dir.path().join(basename);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    write(&mut options.open(&path)?)?;
    let _ = dir.keep();
    Ok(path)
}

pub(crate) fn cleanup_pasted_file<R: tauri::Runtime>(app: &tauri::AppHandle<R>, path: &str) {
    let Ok(cache) = app.path().app_cache_dir() else {
        return;
    };
    cleanup_pasted_file_in_cache(&cache, std::path::Path::new(path));
}

fn cleanup_pasted_file_in_cache(cache: &std::path::Path, source: &std::path::Path) {
    let root = cache.join("pasted");
    let Some(parent) = source.parent() else {
        return;
    };
    if parent.parent() != Some(root.as_path())
        || !root.symlink_metadata().is_ok_and(|m| m.is_dir())
        || !parent.symlink_metadata().is_ok_and(|m| m.is_dir())
    {
        return;
    }
    // Paste and Photos batches use timestamp-random and media-random names.
    if !parent
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.contains('-'))
    {
        return;
    }
    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_dir(parent);
}

#[tauri::command]
pub async fn delete_temp_file<R: tauri::Runtime>(app: tauri::AppHandle<R>, path: String) {
    let _ = tokio::task::spawn_blocking(move || cleanup_pasted_file(&app, &path)).await;
}

pub(crate) fn clean_stale_pasted_files(cache: &std::path::Path) {
    let root = cache.join("pasted");
    if !std::fs::symlink_metadata(&root).is_ok_and(|metadata| metadata.file_type().is_dir()) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Choose the on-disk name for a written temp file. With a real `original` filename (the
/// "send image/video" picker has one) we KEEP it — but only its basename, never a path
/// component — so the user's real name + extension survive to the chat list and the media
/// preview (a `.mov` stays `.mov`, not a MIME-derived `pasted-….quicktim`). For nameless
/// clipboard/screenshot bytes we synthesize `pasted-<ts>.<ext>`, sanitizing `ext` to a short
/// alphanumeric suffix (never trusted for a path).
pub(super) fn temp_file_basename(ext: &str, original: Option<&str>, ts: u128) -> String {
    if let Some(base) = original
        .and_then(|o| std::path::Path::new(o).file_name())
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|b| !b.is_empty() && *b != "." && *b != "..")
    {
        return base.to_string();
    }
    let ext: String = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    let ext = if ext.is_empty() { "png" } else { &ext };
    format!("pasted-{ts}.{ext}")
}

/// Return a received file's decrypted bytes (for inline preview, e.g. images). Returned as a
/// raw IPC response (ArrayBuffer in JS) to avoid the overhead of a JSON number array.
#[tauri::command]
pub async fn read_file<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: tauri::State<'_, NodeState>,
    file_conv: String,
) -> Result<tauri::ipc::Response, CommandError> {
    let admission = RuntimeAdmission::capture_current(app.state::<AppState>().inner(), &state)?;
    let id = parse_channel_id(&file_conv)?;
    let bytes = admission
        .clone()
        .blocking(move |runtime, _| runtime.handle().read_file(id).map_err(CommandError::from))
        .await?;
    admission
        .with_runtime(move |_| Ok(tauri::ipc::Response::new(bytes)))
        .await
}

/// Return DURABLE chat-media bytes (image/screenshot/video) from the media store for inline
/// preview. Distinct from `read_file`, which reassembles the transient chunks (gone after a
/// save/prune): media is copied to the store on send + receive-complete, so this survives
/// prune AND restart. Errors if no media is stored for `file_conv` (caller should not call
/// it for a generic attachment). Returned as a raw IPC response (ArrayBuffer in JS).
#[tauri::command]
pub async fn read_media<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: tauri::State<'_, NodeState>,
    file_conv: String,
) -> Result<tauri::ipc::Response, CommandError> {
    let admission = RuntimeAdmission::capture_current(app.state::<AppState>().inner(), &state)?;
    let id = parse_channel_id(&file_conv)?;
    let bytes = admission
        .clone()
        .blocking(move |runtime, _| {
            runtime
                .handle()
                .read_media_checked(id)?
                .ok_or_else(|| CommandError::from("no stored media for this file".to_string()))
        })
        .await?;
    admission
        .with_runtime(move |_| Ok(tauri::ipc::Response::new(bytes)))
        .await
}

async fn preview_decode_admission(
    decode: std::sync::Arc<tokio::sync::Semaphore>,
    wait: std::time::Duration,
) -> Result<tokio::sync::OwnedSemaphorePermit, CommandError> {
    tokio::time::timeout(wait, decode.acquire_owned())
        .await
        .map_err(|_| CommandError::Validation("preview worker busy".into()))?
        .map_err(|_| CommandError::Internal("preview worker closed".into()))
}

/// The observer deadline includes semaphore, runtime and blocking-pool admission.
/// Once spawned, the detached parent owns the runtime guard until its real child
/// settles, even when the observer times out. Only short authority checks hold
/// session/app-lock guards; file reads and decoding never hold those guards.
async fn media_preview_query<T: Send + 'static>(
    admission: RuntimeAdmission,
    lock_revision: u64,
    deadline: std::time::Instant,
    queue: std::sync::Arc<tokio::sync::Semaphore>,
    decode: std::sync::Arc<tokio::sync::Semaphore>,
    query: impl FnOnce(std::sync::Arc<mesh_talk_core::node::Node>) -> Result<T, CommandError>
    + Send
    + 'static,
) -> Result<T, CommandError> {
    tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), async move {
        let queued = queue
            .try_acquire_owned()
            .map_err(|_| CommandError::Validation("preview queue full".into()))?;
        let decoding = preview_decode_admission(
            decode,
            deadline.saturating_duration_since(std::time::Instant::now()),
        )
        .await?;
        admission
            .detached(move |runtime, admission| {
                Box::pin(async move {
                    admission.checked_at_lock_revision(runtime, lock_revision, || Ok(()))?;
                    let node = runtime.handle();
                    let bytes = tokio::task::spawn_blocking(move || {
                        let _queued = queued;
                        let _decoding = decoding;
                        // A timed-out pool waiter must not begin expensive obsolete work.
                        if std::time::Instant::now() >= deadline {
                            return Err(CommandError::Validation(
                                "preview deadline elapsed".into(),
                            ));
                        }
                        query(node)
                    })
                    .await
                    .map_err(|_| CommandError::Internal("preview worker terminated".into()))??;
                    admission.checked_at_lock_revision(runtime, lock_revision, || Ok(bytes))
                })
            })
            .await
    })
    .await
    .map_err(|_| CommandError::Validation("preview deadline elapsed".into()))?
}

/// Ephemeral PNG thumbnails transported as raw binary IPC; no plaintext disk cache.
#[tauri::command]
pub async fn read_media_preview<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: tauri::State<'_, NodeState>,
    file_conv: String,
) -> Result<tauri::ipc::Response, CommandError> {
    static QUEUE: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(64)));
    static DECODE: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(1)));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let session = app.state::<AppState>();
    let admission = RuntimeAdmission::capture_current(session.inner(), &state)?;
    let lock_revision = session.app_lock().authorization_revision()?;
    let id = parse_channel_id(&file_conv)?;
    let bytes = media_preview_query(
        admission,
        lock_revision,
        deadline,
        QUEUE.clone(),
        DECODE.clone(),
        move |node| node.read_media_preview(id).map_err(CommandError::from),
    )
    .await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[tokio::test]
    async fn preview_decode_wait_times_out_without_releasing_actual_work_capacity() {
        let decode = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let active = decode.acquire().await.unwrap();
        assert!(matches!(
            preview_decode_admission(decode.clone(), std::time::Duration::ZERO).await,
            Err(CommandError::InvalidInput(_))
        ));
        assert_eq!(decode.available_permits(), 0);
        drop(active);
        let recovered = preview_decode_admission(decode.clone(), std::time::Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(decode.available_permits(), 0);
        drop(recovered);
        assert_eq!(decode.available_permits(), 1);
    }

    #[tokio::test]
    async fn automatic_save_rejects_another_account_before_waiting_for_its_runtime() {
        let root = tempfile::tempdir().unwrap();
        let app = AppState::new(crate::services::auth_service::AuthService::new(
            std::sync::Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
            )),
        ));
        let user = crate::services::user::User {
            user_id: "bob".into(),
            account_login_name: None,
            name: "bob".into(),
            display_name: "Bob".into(),
            address: "local".into(),
            created_at: 0,
            last_seen: 0,
            is_online: true,
        };
        app.session().publish("session".into(), user, "pw".into());
        let error = save_file_to_dir_for_owner(
            app,
            NodeState::empty(),
            "alice",
            mesh_talk_core::eventlog::ConversationId::new([1; 32]),
            root.path().join("downloads").to_string_lossy().into_owned(),
            Some("other-device".into()),
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("session owner mismatch"),
            "{error}"
        );
        assert!(!root.path().join("downloads").exists());
    }

    pub(in crate::chat_commands) fn file_command_app()
    -> (tempfile::TempDir, tauri::App<tauri::test::MockRuntime>) {
        let root = tempfile::tempdir().unwrap();
        let app = AppState::new(crate::services::auth_service::AuthService::new(
            std::sync::Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
            )),
        ));
        app.session().publish(
            "session".into(),
            crate::services::user::User {
                user_id: "alice".into(),
                account_login_name: None,
                name: "alice".into(),
                display_name: "Alice".into(),
                address: "local".into(),
                created_at: 0,
                last_seen: 0,
                is_online: true,
            },
            "pw".into(),
        );
        let app = tauri::test::mock_builder()
            .manage(app)
            .manage(NodeState::empty())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        (root, app)
    }

    #[tokio::test]
    async fn preview_deadline_bounds_runtime_writer_wait_without_starting_work() {
        let (_root, app) = file_command_app();
        let state = app.state::<NodeState>();
        let admission =
            RuntimeAdmission::capture_current(app.state::<AppState>().inner(), &state).unwrap();
        let revision = app
            .state::<AppState>()
            .app_lock()
            .authorization_revision()
            .unwrap();
        let queue = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let decode = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let held = state.0.write().await;
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            media_preview_query(
                admission,
                revision,
                std::time::Instant::now() + std::time::Duration::from_millis(20),
                queue.clone(),
                decode.clone(),
                |_| -> Result<(), CommandError> { panic!("blocked runtime cannot start query") },
            ),
        )
        .await
        .expect("observer deadline must cover runtime lock admission");
        assert!(matches!(result, Err(CommandError::InvalidInput(_))));
        assert_eq!(queue.available_permits(), 1);
        assert_eq!(decode.available_permits(), 1);
        drop(held);
    }

    #[tokio::test]
    async fn preview_timeout_keeps_actual_worker_owned_without_holding_session_lock() {
        let (root, app) = file_command_app();
        let runtime = mesh_talk_core::node::NodeRuntime::start(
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
        let state = app.state::<NodeState>();
        *state.0.write().await = Some(runtime);
        let admission =
            RuntimeAdmission::capture_current(app.state::<AppState>().inner(), &state).unwrap();
        let revision = app
            .state::<AppState>()
            .app_lock()
            .authorization_revision()
            .unwrap();
        let queue = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let decode = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let task = tokio::spawn(media_preview_query(
            admission,
            revision,
            std::time::Instant::now() + std::time::Duration::from_secs(1),
            queue.clone(),
            decode.clone(),
            move |_node| {
                let _ = entered.send(());
                blocked.recv().unwrap();
                Ok(())
            },
        ));
        started.await.unwrap();
        let app_state = app.state::<AppState>().inner().clone();
        let observed = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            tokio::task::spawn_blocking(move || app_state.session().capture()),
        )
        .await;
        let result = task.await.unwrap();
        let queue_held = queue.available_permits() == 0;
        let decode_held = decode.available_permits() == 0;
        let runtime_held = state.0.try_write().is_err();
        release.send(()).unwrap();
        let recovered = tokio::time::timeout(std::time::Duration::from_secs(2), decode.acquire())
            .await
            .unwrap()
            .unwrap();
        drop(recovered);
        let retired = tokio::time::timeout(std::time::Duration::from_secs(2), state.0.write())
            .await
            .unwrap()
            .take()
            .unwrap();
        retired.stop().await;
        assert!(
            observed.is_ok(),
            "decoding cannot hold the unrelated session capture lock"
        );
        assert!(matches!(result, Err(CommandError::InvalidInput(_))));
        assert!(
            queue_held && decode_held && runtime_held,
            "timed-out actual work retains all lifecycle and resource owners"
        );
        assert_eq!(queue.available_permits(), 1);
    }

    #[tokio::test]
    async fn pending_sticker_sources_rejects_wrong_owner_without_runtime_wait() {
        let (_root, app) = file_command_app();
        let state = app.state::<NodeState>();
        let _held = state.0.write().await;
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            pending_sticker_sources(
                app.state(),
                app.state(),
                "bob".into(),
                "account".into(),
                None,
                Some(32),
            ),
        )
        .await
        .expect("wrong owner cannot wait for runtime");
        assert!(
            result
                .err()
                .unwrap()
                .to_string()
                .contains("session owner mismatch")
        );
    }

    #[tokio::test]
    async fn local_image_dimensions_requires_current_owner_and_reads_selected_source() {
        let (root, app) = file_command_app();
        let runtime = mesh_talk_core::node::NodeRuntime::start(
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
        let state = app.state::<NodeState>();
        *state.0.write().await = Some(runtime);
        let source = root.path().join("selected.png");
        image::DynamicImage::new_rgba8(30, 15)
            .save_with_format(&source, image::ImageFormat::Png)
            .unwrap();
        let dimensions = local_image_dimensions(
            app.state(),
            app.state(),
            "alice".into(),
            source.to_string_lossy().into_owned(),
        )
        .await;
        let missing = local_image_dimensions(
            app.state(),
            app.state(),
            "alice".into(),
            root.path()
                .join("missing.png")
                .to_string_lossy()
                .into_owned(),
        )
        .await;
        let held = state.0.write().await;
        let wrong_owner = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            local_image_dimensions(
                app.state(),
                app.state(),
                "bob".into(),
                source.to_string_lossy().into_owned(),
            ),
        )
        .await;
        drop(held);
        let runtime = state.0.write().await.take().unwrap();
        runtime.stop().await;
        assert_eq!(dimensions.unwrap(), Some([30, 15]));
        assert_eq!(missing.unwrap(), None);
        assert!(
            wrong_owner
                .expect("wrong owner must not wait for runtime")
                .unwrap_err()
                .to_string()
                .contains("session owner mismatch")
        );
    }

    #[tokio::test]
    async fn registered_sticker_source_rejects_wrong_owner_before_waiting_for_runtime() {
        let (_root, app) = file_command_app();
        let state = app.state::<NodeState>();
        let _held = state.0.write().await;
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            register_sticker_source(
                app.state(),
                app.state(),
                "bob".into(),
                "account".into(),
                "sticker.png".into(),
                vec![],
            ),
        )
        .await
        .expect("wrong owner must not wait for runtime");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("session owner mismatch")
        );
    }

    #[tokio::test]
    async fn registered_sticker_source_requires_current_crypto_account_and_valid_image() {
        let (root, app) = file_command_app();
        let runtime = mesh_talk_core::node::NodeRuntime::start(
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
        let account = runtime.handle().account_id();
        *app.state::<NodeState>().0.write().await = Some(runtime);
        let wrong_account = register_sticker_source(
            app.state(),
            app.state(),
            "alice".into(),
            "another-account".into(),
            "sticker.png".into(),
            vec![],
        )
        .await
        .unwrap_err();
        assert!(
            wrong_account
                .to_string()
                .contains("runtime account mismatch"),
            "sticker registration must reject a different runtime account"
        );
        let wrong_demand = pending_sticker_sources(
            app.state(),
            app.state(),
            "alice".into(),
            "another-account".into(),
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(
            wrong_demand
                .to_string()
                .contains("runtime account mismatch")
        );
        let empty = pending_sticker_sources(
            app.state(),
            app.state(),
            "alice".into(),
            account.clone(),
            None,
            None,
        )
        .await
        .unwrap();
        assert!(empty.items.is_empty());
        assert!(empty.next_cursor.is_none());
        for (cursor, limit) in [
            (None, Some(0)),
            (None, Some(65)),
            (Some("bad".into()), None),
        ] {
            assert!(
                pending_sticker_sources(
                    app.state(),
                    app.state(),
                    "alice".into(),
                    account.clone(),
                    cursor,
                    limit,
                )
                .await
                .is_err()
            );
        }
        let name = "mt-sticker-v1-cGFjazpleGFtcGxlOndhdmUK8J-Riw.png";
        let bytes = hex::decode("89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63f8cfc0f01f00050001ff89993d1d0000000049454e44ae426082").unwrap();
        let valid = register_sticker_source(
            app.state(),
            app.state(),
            "alice".into(),
            account.clone(),
            name.into(),
            bytes,
        )
        .await;
        let invalid = register_sticker_source(
            app.state(),
            app.state(),
            "alice".into(),
            account.clone(),
            name.into(),
            b"not an image".to_vec(),
        )
        .await;
        let oversized = register_sticker_source(
            app.state(),
            app.state(),
            "alice".into(),
            account,
            name.into(),
            vec![0; mesh_talk_core::file::sticker::MAX_STICKER_BYTES + 1],
        )
        .await;
        app.state::<NodeState>()
            .0
            .write()
            .await
            .take()
            .unwrap()
            .stop()
            .await;
        valid.unwrap();
        assert!(invalid.is_err());
        assert!(oversized.is_err());
    }

    #[test]
    fn video_export_requires_matching_extension_and_header() {
        let dir = tempfile::tempdir().unwrap();
        for (name, valid) in [
            ("clip.MP4", true),
            ("clip.webm", false),
            ("clip.mp4.desktop", false),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"0000ftypisom").unwrap();
            assert_eq!(super::validate_video_export(&path).is_ok(), valid);
        }
    }

    #[test]
    fn camera_video_accepts_only_known_containers() {
        assert_eq!(camera_video_extension(b"....ftypisom").unwrap(), "mp4");
        assert_eq!(
            camera_video_extension(&[0x1a, 0x45, 0xdf, 0xa3]).unwrap(),
            "webm"
        );
        assert!(camera_video_extension(b"").is_err());
        assert!(camera_video_extension(b"not a recording").is_err());
    }

    #[test]
    fn late_media_cleanup_removes_only_unhanded_files_then_the_empty_batch() {
        let cache = tempfile::tempdir().unwrap();
        let dir = cache.path().join("pasted/media-session");
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("a.jpg");
        let video = dir.join("b.mov");
        std::fs::write(&photo, b"photo").unwrap();
        std::fs::write(&video, b"video").unwrap();
        cleanup_pasted_file_in_cache(cache.path(), &photo);
        assert!(!photo.exists());
        assert_eq!(std::fs::read(&video).unwrap(), b"video");
        cleanup_pasted_file_in_cache(cache.path(), &video);
        assert!(!dir.exists());
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("a.jpg"), b"keep").unwrap();
            std::os::unix::fs::symlink(outside.path(), &dir).unwrap();
            cleanup_pasted_file_in_cache(cache.path(), &photo);
            assert!(photo.exists());
        }
    }

    #[test]
    fn failed_media_staging_reclaims_only_its_own_partial_write() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let sibling =
            stage_media_file(root.path(), "photo.jpg", 42, |f| f.write_all(b"keep")).unwrap();
        let error = stage_media_file(root.path(), "photo.jpg", 42, |f| {
            f.write_all(b"partial")?;
            Err(std::io::Error::other("synthetic disk failure"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "synthetic disk failure");
        assert!(stage_media_file(root.path(), "", 42, |_| Ok(())).is_err());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
        assert_eq!(std::fs::read(sibling).unwrap(), b"keep");
    }

    #[test]
    fn pasted_bytes_use_an_isolated_cache_path_and_reject_oversized_input() {
        let cache = tempfile::tempdir().unwrap();
        let bytes = b"image bytes";
        let saved =
            write_temp_file_in_cache(cache.path(), bytes, "png", Some("photo.png"), 42).unwrap();
        assert!(saved.starts_with(cache.path()));
        assert_eq!(saved.file_name().unwrap(), "photo.png");
        assert_eq!(std::fs::read(&saved).unwrap(), bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&saved).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                std::fs::metadata(saved.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        assert!(
            write_temp_file_in_cache(
                cache.path(),
                &vec![0; 64 * 1024 * 1024 + 1],
                "png",
                None,
                43
            )
            .is_err()
        );
    }
}
