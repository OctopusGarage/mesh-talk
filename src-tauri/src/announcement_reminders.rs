//! Device-private last dismissed announcement revision, ordered by dismissal.
use crate::{
    chat_commands::NodeState, commands::CommandError, config_store, device_profile::DeviceProfile,
    state::AppState,
};
use serde::Deserialize;
use std::{collections::HashSet, path::Path, sync::Mutex};

type Marker = (String, String);
type Markers = Vec<Marker>;
static WRITER: Mutex<()> = Mutex::new(());
const LIMIT: usize = 256;
const MAX_BYTES: u64 = 160 * 1024;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Request {
    Load { legacy: Option<Markers> },
    Dismiss { channel: String, revision: String },
}
fn validate(markers: &[Marker]) -> Result<(), CommandError> {
    let mut channels = HashSet::new();
    if markers.len() > LIMIT
        || markers.iter().any(|(channel, revision)| {
            [channel, revision].iter().any(|id| {
                id.is_empty()
                    || id.len() > 128
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            }) || !channels.insert(channel)
        })
    {
        return Err(CommandError::InvalidInput(
            "invalid announcement version markers".into(),
        ));
    }
    Ok(())
}
fn read(path: &Path) -> Result<Option<Markers>, CommandError> {
    let rows: Option<Markers> = config_store::read_optional_json(path, MAX_BYTES)?;
    if let Some(rows) = &rows {
        validate(rows)?;
    }
    Ok(rows)
}

fn update(
    path: &Path,
    request: Request,
    authorize: impl FnOnce(Option<config_store::PreparedAccountWrite>) -> Result<(), CommandError>,
) -> Result<Option<Markers>, CommandError> {
    let _guard = WRITER
        .lock()
        .map_err(|_| CommandError::Internal("announcement reminder writer unavailable".into()))?;
    let existing = read(path)?;
    let (markers, changed) = match request {
        Request::Load { legacy } => match existing {
            Some(existing) => (Some(existing), false),
            None => {
                if let Some(ref legacy) = legacy {
                    validate(legacy)?;
                }
                let changed = legacy.is_some();
                (legacy, changed)
            }
        },
        Request::Dismiss { channel, revision } => {
            validate(&[(channel.clone(), revision.clone())])?;
            let mut markers = existing.ok_or_else(|| {
                CommandError::InvalidInput("announcement markers have not been loaded".into())
            })?;
            markers.retain(|(id, _)| id != &channel);
            markers.push((channel, revision));
            if markers.len() > LIMIT {
                markers.remove(0);
            }
            (Some(markers), true)
        }
    };
    let staged = if changed {
        Some(config_store::prepare_account_write(path, &markers)?)
    } else {
        None
    };
    authorize(staged)?;
    Ok(markers)
}

#[tauri::command]
pub(crate) async fn local_announcement_reminders(
    owner: String,
    account: String,
    request: Request,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Option<Markers>, CommandError> {
    let profile = DeviceProfile::capture(&app, &node, &owner, account)?;
    tokio::task::spawn_blocking(move || {
        update(
            &profile.directory.join("announcement-reminders.json"),
            request,
            |prepared| {
                profile.with_current(|| prepared.map_or(Ok(()), |write| write.commit_durable()))
            },
        )
    })
    .await
    .map_err(|e| CommandError::Internal(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    fn commit(write: Option<config_store::PreparedAccountWrite>) -> Result<(), CommandError> {
        write.map_or(Ok(()), |write| write.commit_durable())
    }
    #[test]
    fn import_and_dismiss_survive_reopen_retain_order_and_rollback_on_retirement() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("markers.json");
        let legacy = (0..LIMIT)
            .map(|id| (id.to_string(), "old".into()))
            .collect::<Markers>();
        let load = || Request::Load {
            legacy: Some(legacy.clone()),
        };
        let dismiss = |channel: &str, rev: &str| Request::Dismiss {
            channel: channel.into(),
            revision: rev.into(),
        };
        assert_eq!(update(&path, load(), commit).unwrap(), Some(legacy.clone()));
        update(&path, dismiss("0", "new"), commit).unwrap();
        update(&path, dismiss("extra", "first"), commit).unwrap();
        assert!(
            update(&path, dismiss("0", "retired"), |_| Err(
                CommandError::Authorization("retired".into())
            ))
            .is_err()
        );
        for _ in 0..2 {
            let saved = update(&path, load(), commit).unwrap().unwrap();
            assert_eq!(saved.len(), LIMIT);
            assert_eq!(saved[LIMIT - 2], ("0".into(), "new".into()));
            assert_eq!(saved[LIMIT - 1], ("extra".into(), "first".into()));
            assert!(saved.iter().all(|(id, _)| id != "1"));
        }
        std::fs::write(&path, b"truncated").unwrap();
        assert!(update(&path, load(), commit).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"truncated");
    }
}
