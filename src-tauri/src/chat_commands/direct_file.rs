//! Live file actions are scoped to one unlocked installation. The renderer
//! supplies a destination only after the local user selects it.
use super::NodeState;
use crate::{commands::CommandError, runtime_admission::RuntimeAdmission, state::AppState};
use mesh_talk_core::node::direct_file::{Authority, Protection};
use std::{io, path::PathBuf, sync::Arc};

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DirectAction {
    List,
    Queue {
        file: String,
        wanted: Option<bool>,
    },
    Label {
        file: Option<String>,
        account: String,
        device: String,
    },
    Download {
        file: String,
        protection: Option<Protection>,
    },
    Devices {
        account: String,
    },
    Send {
        account: String,
        device: String,
        path: PathBuf,
        #[serde(default)]
        protection: Protection,
        #[serde(default)]
        checksum: bool,
    },
    Answer {
        id: String,
        path: Option<PathBuf>,
    },
    Cancel {
        id: String,
    },
}

#[tauri::command]
pub async fn owner_direct_file(
    owner: String,
    action: DirectAction,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<serde_json::Value, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let revision = app.app_lock().authorization_revision()?;
    let handle = admission.with_runtime(|r| Ok(r.handle())).await?;
    let expected = Arc::downgrade(&handle);
    let state = node.inner().clone();
    let guard = admission.clone();
    let auth: Authority = Arc::new(move |commit| {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let slot = state.0.try_read().map_err(|_| denied())?;
        let runtime = slot.as_ref().ok_or_else(denied)?;
        if !Arc::ptr_eq(&runtime.handle(), &expected.upgrade().ok_or_else(denied)?) {
            return Err(denied());
        }
        guard
            .checked_at_lock_revision(runtime, revision, || Ok(commit()))
            .map_err(|_| denied())?
    });
    let unavailable = || CommandError::Validation("direct transfer unavailable".into());
    match action {
        DirectAction::Download { file, protection } => {
            static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
            let _slot = SLOTS.try_acquire().map_err(|_| unavailable())?;
            handle
                .download_personal_file(super::parse_channel_id(&file)?, protection, auth)
                .await
                .map_err(|_| unavailable())?;
            return Ok(serde_json::Value::Null);
        }
        DirectAction::Label {
            account,
            device,
            file,
        } => {
            auth(&mut || Ok(())).map_err(|_| unavailable())?;
            let label = handle
                .direct_device_label(
                    &account,
                    &device,
                    file.as_deref().map(super::parse_channel_id).transpose()?,
                )
                .await
                .map_err(|_| unavailable())?;
            auth(&mut || Ok(())).map_err(|_| unavailable())?;
            return Ok(serde_json::Value::String(label));
        }
        DirectAction::Queue { file, wanted } => {
            let id = super::parse_channel_id(&file)?;
            return admission
                .blocking_at_commit(move |runtime, guard, _| {
                    guard.checked_at_lock_revision(runtime, revision, || {
                        runtime
                            .handle()
                            .personal_download_request(id, wanted)
                            .map(serde_json::Value::Bool)
                            .map_err(|_| unavailable())
                    })
                })
                .await;
        }
        _ => {}
    }
    if let DirectAction::Send {
        account,
        device,
        path,
        protection,
        checksum,
    } = action
    {
        handle
            .start_direct_file(account, device, path, protection, checksum, auth)
            .await
            .map_err(|_| unavailable())?;
        return Ok(serde_json::Value::Null);
    }
    let slot = node.0.read().await;
    let runtime = slot.as_ref().ok_or_else(unavailable)?;
    if !Arc::ptr_eq(&handle, &runtime.handle()) {
        return Err(unavailable());
    }
    admission.checked_at_lock_revision(runtime, revision, || {
        match action {
            DirectAction::List => return Ok(serde_json::json!(handle.direct_file_transfers())),
            DirectAction::Devices { account } => {
                return Ok(serde_json::json!(handle.direct_file_devices(&account)));
            }
            DirectAction::Answer { id, path } => handle.answer_direct_file(
                id.parse().map_err(|_| unavailable())?,
                path.map(|p| (p, auth)),
            ),
            DirectAction::Cancel { id } => {
                handle.cancel_direct_file(id.parse().map_err(|_| unavailable())?)
            }
            DirectAction::Send { .. }
            | DirectAction::Queue { .. }
            | DirectAction::Download { .. }
            | DirectAction::Label { .. } => unreachable!(),
        }
        .map_err(|_| unavailable())?;
        Ok(serde_json::Value::Null)
    })
}

#[cfg(test)]
mod tests {
    use super::DirectAction;
    #[test]
    fn direct_send_accepts_only_known_protection_values() {
        for (value, expected) in [
            ("encrypted", Some(super::Protection::Encrypted)),
            ("plaintext", Some(super::Protection::Plaintext)),
            ("automatic", None),
        ] {
            let action = serde_json::json!({"kind":"send","account":"peer","device":"one","path":"file","protection":value});
            let parsed = serde_json::from_value::<DirectAction>(action);
            match (parsed, expected) {
                (Ok(DirectAction::Send { protection, .. }), Some(mode)) => {
                    assert_eq!(protection, mode)
                }
                (Err(_), None) => {}
                _ => panic!("unexpected protection selection for {value}"),
            }
        }
    }

    #[test]
    fn direct_send_requires_explicit_checksum_opt_in() {
        for selected in [None, Some(false), Some(true)] {
            let mut action =
                serde_json::json!({"kind":"send","account":"peer","device":"one","path":"file"});
            if let Some(value) = selected {
                action["checksum"] = value.into();
            }
            let DirectAction::Send {
                protection,
                checksum,
                ..
            } = serde_json::from_value(action).unwrap()
            else {
                panic!()
            };
            assert_eq!(protection, super::Protection::Encrypted);
            assert_eq!(checksum, selected.unwrap_or(false));
        }
    }
}
