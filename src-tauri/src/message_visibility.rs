//! Device-local display preferences. Message bodies never enter this file.
use crate::{commands::CommandError, config_store, state::AppState};
use std::{collections::BTreeSet, path::Path, sync::Mutex};

type Marker = (String, String);
type Markers = BTreeSet<Marker>;
static WRITER: Mutex<()> = Mutex::new(());
const FILE: &str = "hidden-messages-v1.json";
const LIMIT: usize = 65536;

fn valid(marker: &Marker) -> bool {
    let (conversation, message) = marker;
    (conversation.starts_with("account:") || conversation.starts_with("channel:"))
        && conversation.len() <= 200
        && !message.is_empty()
        && message.len() <= 200
}

fn read(path: &Path) -> Result<Option<Markers>, CommandError> {
    // Each of the two 200-byte IDs may expand sixfold when JSON-escaped.
    let markers: Option<Markers> =
        config_store::read_optional_json(path, (LIMIT * 2440 + 2) as u64)?;
    if let Some(markers) = &markers
        && (markers.len() > LIMIT || !markers.iter().all(valid))
    {
        return Err(CommandError::Io("Invalid stored message markers".into()));
    }
    Ok(markers)
}

async fn access<T: Send + 'static>(
    app: AppState,
    owner: String,
    operation: impl FnOnce(Option<Markers>) -> Result<(T, Option<Markers>), CommandError>
    + Send
    + 'static,
) -> Result<T, CommandError> {
    let lease = app
        .session()
        .capture()
        .map_err(CommandError::Authorization)?;
    if lease.owner() != owner {
        return Err(CommandError::Authorization("session owner mismatch".into()));
    }
    let revision = app.app_lock().authorization_revision()?;
    let path = config_store::account_path(&crate::data_dir(), &owner, FILE)
        .ok_or_else(|| CommandError::InvalidInput("invalid local owner".into()))?;
    tokio::task::spawn_blocking(move || {
        let _guard = WRITER
            .lock()
            .map_err(|_| CommandError::Internal("message visibility lock unavailable".into()))?;
        let (result, update) = operation(read(&path)?)?;
        let prepared = update
            .as_ref()
            .map(|value| config_store::prepare_account_write(&path, value))
            .transpose()?;
        config_store::with_account_lease(&app, &lease, FILE, |_| {
            app.app_lock().with_unchanged_revision(revision, || {
                if let Some(write) = prepared {
                    write.commit_durable()?;
                }
                Ok(result)
            })
        })
    })
    .await
    .map_err(|_| CommandError::Internal("message visibility operation terminated".into()))?
}

#[tauri::command]
pub(crate) async fn load_hidden_messages(
    owner: String,
    legacy: Option<Markers>,
    app: tauri::State<'_, AppState>,
) -> Result<Option<Markers>, CommandError> {
    access(app.inner().clone(), owner, move |existing| {
        if let Some(existing) = existing {
            return Ok((Some(existing), None));
        }
        let Some(legacy) = legacy else {
            return Ok((None, None));
        };
        if legacy.len() > LIMIT || !legacy.iter().all(valid) {
            return Err(CommandError::InvalidInput(
                "invalid legacy message markers".into(),
            ));
        }
        Ok((Some(legacy.clone()), Some(legacy)))
    })
    .await
}
#[tauri::command]
pub(crate) async fn set_message_hidden(
    owner: String,
    conversation: String,
    message: String,
    hidden: bool,
    app: tauri::State<'_, AppState>,
) -> Result<(), CommandError> {
    let marker = (conversation, message);
    if !valid(&marker) {
        return Err(CommandError::InvalidInput("invalid message marker".into()));
    }
    access(app.inner().clone(), owner, move |existing| {
        let mut existing = existing.ok_or_else(|| {
            CommandError::InvalidInput("message visibility has not been loaded".into())
        })?;
        let changed = if hidden {
            existing.insert(marker)
        } else {
            existing.remove(&marker)
        };
        if existing.len() > LIMIT {
            return Err(CommandError::InvalidInput(
                "too many hidden messages".into(),
            ));
        }
        Ok(((), changed.then_some(existing)))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_existing_markers_cannot_authorize_reveal_or_replacement() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(FILE);
        assert!(read(&path).unwrap().is_none());
        let invalid = br#"[["channel:team","kept"],["unknown","bad"]]"#;
        std::fs::write(&path, invalid).unwrap();
        assert!(matches!(read(&path), Err(CommandError::Io(_))));
        assert_eq!(std::fs::read(&path).unwrap(), invalid);
    }
}
