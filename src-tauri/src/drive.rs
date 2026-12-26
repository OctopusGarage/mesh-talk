//! Drive operations retain the runtime lease and revalidate on publication.
use crate::{
    chat_commands::{NodeState, parse_channel_id},
    commands::CommandError,
    runtime_admission::RuntimeAdmission,
    state::AppState,
};
use mesh_talk_core::{
    file::FileKind,
    node::{DriveAction, DrivePage, DriveSource},
};

static JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
fn reserve() -> Result<tokio::sync::SemaphorePermit<'static>, CommandError> {
    JOBS.try_acquire()
        .map_err(|_| CommandError::InvalidInput("Drive is busy".into()))
}
#[tauri::command]
pub async fn owner_drive(
    owner: String,
    action: DriveAction,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<DrivePage, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Drive)
        .await?;
    let permit = reserve()?;
    admission
        .blocking_at_commit(move |runtime, session, revision| {
            let _permit = permit;
            let result = runtime.handle().drive(action, |commit| {
                session.authorize_at_lock_revision(runtime, revision, commit)
            })?;
            session.checked_at_lock_revision(runtime, revision, || Ok(result))
        })
        .await
}

#[tauri::command]
pub async fn owner_drive_send_copy(
    owner: String,
    id: String,
    revision: i64,
    target: String,
    group: bool,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Drive)
        .await?;
    let permit = reserve()?;
    let (dir, path, lock, permit) = admission
        .clone()
        .blocking_at_commit(move |runtime, session, lock| {
            let dir = tempfile::tempdir().map_err(|e| CommandError::Internal(e.to_string()))?;
            let path = runtime
                .handle()
                .drive_copy_to(id, revision, dir.path(), |commit| {
                    session.authorize_at_lock_revision(runtime, lock, commit)
                })?;
            Ok((dir, path, lock, permit))
        })
        .await?;
    admission
        .detached(move |runtime, session| {
            Box::pin(async move {
                let _keep = (dir, permit);
                let handle = runtime.handle();
                if group {
                    handle
                        .enqueue_file_channel_progress_expiring_if(
                            parse_channel_id(&target)?,
                            &path,
                            FileKind::File,
                            |_| {},
                            None,
                            |commit| session.authorize_at_lock_revision(runtime, lock, commit),
                        )
                        .await?;
                } else {
                    handle
                        .enqueue_file_to_account_progress_if(
                            &target,
                            &path,
                            FileKind::File,
                            |_| {},
                            |commit| session.authorize_at_lock_revision(runtime, lock, commit),
                        )
                        .await?;
                }
                Ok(())
            })
        })
        .await
}

#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum RemoteAction {
    OpenLink {
        link: String,
        path: std::path::PathBuf,
    },
    Place {
        id: String,
        revision: i64,
    },
    Resume {
        id: String,
        revision: i64,
    },
    Replica {
        id: String,
        revision: i64,
        operation: mesh_talk_core::node::ReplicaAction,
    },
    List {
        offset: u32,
        group: Option<String>,
    },
    Save {
        sha256: Option<String>,
        #[serde(default)]
        alternatives: Vec<DriveSource>,
        sync: Option<bool>,
        group: Option<String>,
        id: String,
        revision: i64,
        name: String,
    },
    Download {
        sha256: Option<String>,
        #[serde(default)]
        alternatives: Vec<DriveSource>,
        id: String,
        revision: i64,
        path: std::path::PathBuf,
    },
}
#[tauri::command]
pub async fn owner_drive_remote(
    owner: String,
    source: String,
    device: String,
    action: RemoteAction,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<DrivePage, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Drive)
        .await?;
    let lock = app.app_lock().authorization_revision()?;
    let permit = reserve()?;
    if let RemoteAction::Save {
        sha256,
        alternatives,
        id,
        revision,
        name,
        group,
        sync,
    } = action
    {
        mesh_talk_core::node::DriveEntry::validate_name(&name)?;
        let receipt = if sync == Some(true) {
            if group.is_some() || !alternatives.is_empty() {
                return Err(CommandError::InvalidInput("Invalid sync scope".into()));
            }
            let (peer, remote, account) = (device.clone(), id.clone(), source.clone());
            let done = admission
                .clone()
                .blocking_at_commit(move |runtime, session, _| {
                    session.checked_at_lock_revision(runtime, lock, || Ok(()))?;
                    let handle = runtime.handle();
                    if handle.account_id() != account {
                        return Err(CommandError::InvalidInput("Wrong sync account".into()));
                    }
                    Ok(handle.drive_sync_received(&peer, &remote)?)
                })
                .await?;
            if done {
                return Ok(DrivePage::default());
            }
            Some((device.clone(), id.clone()))
        } else {
            None
        };
        let (dir, path, permit) = admission
            .clone()
            .detached(move |runtime, session| {
                Box::pin(async move {
                    let dir =
                        tempfile::tempdir().map_err(|e| CommandError::Internal(e.to_string()))?;
                    let path = dir.path().join(name);
                    runtime
                        .handle()
                        .drive_fetch(
                            DriveSource {
                                source,
                                device,
                                id,
                                revision,
                            },
                            alternatives,
                            sha256,
                            &path,
                            |commit| session.authorize_at_lock_revision(runtime, lock, commit),
                        )
                        .await?;
                    Ok((dir, path, permit))
                })
            })
            .await?;
        return admission
            .blocking_at_commit(move |runtime, session, _| {
                let _keep = (dir, permit);
                session.checked_at_lock_revision(runtime, lock, || Ok(()))?;
                if let Some((peer, remote)) = receipt {
                    let page =
                        runtime
                            .handle()
                            .drive_sync_import(&peer, &remote, &path, |commit| {
                                session.authorize_at_lock_revision(runtime, lock, commit)
                            })?;
                    return session.checked_at_lock_revision(runtime, lock, || Ok(page));
                }
                let page = runtime.handle().drive(
                    match group {
                        Some(group) => DriveAction::ArchiveImport { group, path },
                        None => DriveAction::Import {
                            parent: String::new(),
                            path,
                        },
                    },
                    |commit| session.authorize_at_lock_revision(runtime, lock, commit),
                )?;
                session.checked_at_lock_revision(runtime, lock, || Ok(page))
            })
            .await;
    }
    admission
        .detached(move |runtime, session| {
            Box::pin(async move {
                let _permit = permit;
                let handle = runtime.handle();
                let result = match action {
                    RemoteAction::Save { .. } => {
                        unreachable!("save uses a separate blocking import")
                    }
                    RemoteAction::OpenLink { link, path } => {
                        handle
                            .drive_open_link(&link, &path, |commit| {
                                session.authorize_at_lock_revision(runtime, lock, commit)
                            })
                            .await?;
                        DrivePage::default()
                    }
                    RemoteAction::Place { id, revision } => {
                        handle
                            .drive_place(&id, revision, |commit| {
                                session.authorize_at_lock_revision(runtime, lock, commit)
                            })
                            .await?;
                        DrivePage::default()
                    }
                    RemoteAction::Resume { id, revision } => {
                        handle
                            .drive_resume(&id, revision, |commit| {
                                session.authorize_at_lock_revision(runtime, lock, commit)
                            })
                            .await?;
                        DrivePage::default()
                    }
                    RemoteAction::Replica {
                        id,
                        revision,
                        operation,
                    } => {
                        handle
                            .drive_replica(&device, &id, revision, operation, |commit| {
                                session.authorize_at_lock_revision(runtime, lock, commit)
                            })
                            .await?;
                        DrivePage::default()
                    }
                    RemoteAction::List { offset, group } => {
                        handle
                            .drive_browse_scope(&source, &device, offset, group)
                            .await?
                    }
                    RemoteAction::Download {
                        id,
                        revision,
                        path,
                        sha256,
                        alternatives,
                    } => {
                        handle
                            .drive_fetch(
                                DriveSource {
                                    source,
                                    device,
                                    id,
                                    revision,
                                },
                                alternatives,
                                sha256,
                                &path,
                                |commit| session.authorize_at_lock_revision(runtime, lock, commit),
                            )
                            .await?;
                        DrivePage::default()
                    }
                };
                session.checked_at_lock_revision(runtime, lock, || Ok(result))
            })
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_commands_cannot_dispatch_local_mutations() {
        let mut download =
            serde_json::json!({"op":"download","id":"entry","revision":1,"path":"copy"});
        assert!(
            matches!(serde_json::from_value::<RemoteAction>(download.clone()),Ok(RemoteAction::Download{sha256:None,alternatives,..}) if alternatives.is_empty())
        );
        download["sha256"] = serde_json::json!("ab".repeat(32));
        download["alternatives"] =
            serde_json::json!([{"source":"publisher","device":"other","id":"copy"}]);
        assert!(serde_json::from_value::<RemoteAction>(download.clone()).is_err());
        download["alternatives"][0]["revision"] = serde_json::json!(9);
        assert!(
            matches!(serde_json::from_value::<RemoteAction>(download),Ok(RemoteAction::Download{sha256:Some(_),alternatives,..}) if alternatives[0].revision==9)
        );
        let action = serde_json::json!({"op":"trash","id":"entry","revision":1});
        assert!(serde_json::from_value::<RemoteAction>(action.clone()).is_err());
        assert!(serde_json::from_value::<DriveAction>(action).is_ok());
        assert!(
            serde_json::from_value::<RemoteAction>(
                serde_json::json!({"op":"download","id":"entry","path":"copy"})
            )
            .is_err()
        );
    }
}
