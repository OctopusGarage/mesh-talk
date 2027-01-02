//! Device-local, newest-first exact references. Never persist previews or attachment bytes.
use super::{
    AppState, CommandError, NodeState, RuntimeAdmission, SearchReference, SearchReferenceInfo,
};
use crate::config_store;
use serde::Serialize;
use std::{collections::HashSet, path::Path, sync::Mutex};

const FILE: &str = "message-follow-ups-v1.json";
const LIMIT: usize = 1024;
static WRITER: Mutex<()> = Mutex::new(());

fn invalid() -> CommandError {
    CommandError::InvalidInput("invalid follow-up reference".into())
}

fn validate(reference: &SearchReferenceInfo) -> Result<SearchReference, CommandError> {
    let (target, id) = match reference {
        SearchReferenceInfo::Account {
            target,
            message_id: Some(id),
        }
        | SearchReferenceInfo::Channel {
            target,
            message_id: Some(id),
        } => (target, id),
        _ => return Err(invalid()),
    };
    if target.len() > 64
        || id.len() != 64
        || id.bytes().all(|b| b == b'0')
        || target
            .bytes()
            .chain(id.bytes())
            .any(|b| b.is_ascii_uppercase())
    {
        return Err(invalid());
    }
    reference.to_core()
}

fn read(path: &Path) -> Result<Vec<SearchReferenceInfo>, CommandError> {
    let items: Vec<SearchReferenceInfo> =
        config_store::read_optional_json(path, 256 * 1024)?.unwrap_or_default();
    if items.len() > LIMIT || items.iter().collect::<HashSet<_>>().len() != items.len() {
        return Err(invalid());
    }
    for item in &items {
        validate(item)?;
    }
    Ok(items)
}

fn path(owner: &str) -> Result<std::path::PathBuf, CommandError> {
    config_store::account_path(&crate::data_dir(), owner, FILE).ok_or_else(invalid)
}

#[tauri::command]
pub async fn owner_follow_ups(
    owner: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Vec<SearchReferenceInfo>, CommandError> {
    RuntimeAdmission::capture(&app, &node, &owner)?
        .blocking_at_commit(move |runtime, admission, revision| {
            let items = read(&path(&owner)?)?;
            admission.checked_at_lock_revision(runtime, revision, || Ok(items))
        })
        .await
}

#[tauri::command]
pub async fn owner_set_follow_up(
    owner: String,
    reference: SearchReferenceInfo,
    flagged: bool,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Vec<SearchReferenceInfo>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let source = validate(&reference)?;
    admission
        .blocking_at_commit(move |runtime, admission, revision| {
            // Completion must still work after the source disappears.
            if flagged {
                let rows = runtime.handle().search_selected(&[source])?;
                if !matches!(rows.first(), Some(Some(row)) if !row.recalled) {
                    return Err(invalid());
                }
            }
            let path = path(&owner)?;
            let _guard = WRITER
                .lock()
                .map_err(|_| CommandError::Internal("follow-up writer unavailable".into()))?;
            let mut items = read(&path)?;
            let changed = items.contains(&reference) != flagged;
            if changed && flagged {
                if items.len() >= LIMIT {
                    return Err(CommandError::InvalidInput("too many follow-ups".into()));
                }
                items.insert(0, reference);
            } else if changed {
                items.retain(|r| r != &reference);
            }
            let prepared = changed
                .then(|| config_store::prepare_account_write(&path, &items))
                .transpose()?;
            admission.checked_at_lock_revision(runtime, revision, || {
                if let Some(write) = prepared {
                    write.commit_durable()?;
                }
                Ok(items)
            })
        })
        .await
}

#[derive(Serialize)]
pub struct FollowUpPreview {
    who: String,
    from_me: bool,
    wall_clock: u64,
    expires_at_ms: Option<u64>,
    recalled: bool,
    text: String,
    attachment: bool,
}

#[tauri::command]
pub async fn owner_follow_up_previews(
    owner: String,
    references: Vec<SearchReferenceInfo>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Vec<Option<FollowUpPreview>>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    if references.is_empty() || references.len() > 20 {
        return Err(invalid());
    }
    let sources = references
        .iter()
        .map(validate)
        .collect::<Result<Vec<_>, _>>()?;
    admission
        .blocking_at_commit(move |runtime, admission, revision| {
            let items = read(&path(&owner)?)?;
            if !references.iter().all(|r| items.contains(r)) {
                return Err(invalid());
            }
            let rows = runtime.handle().search_selected(&sources)?;
            let previews = rows
                .into_iter()
                .map(|row| {
                    row.map(|row| {
                        let text = if row.recalled {
                            String::new()
                        } else if let Some(file) = &row.file {
                            file.name.chars().take(120).collect()
                        } else {
                            String::from_utf8_lossy(&row.text[..row.text.len().min(480)])
                                .chars()
                                .take(120)
                                .collect()
                        };
                        FollowUpPreview {
                            who: row.who,
                            from_me: row.from_me,
                            wall_clock: row.wall_clock,
                            expires_at_ms: row.expires_at_ms,
                            recalled: row.recalled,
                            text,
                            attachment: row.file.is_some(),
                        }
                    })
                })
                .collect();
            admission.checked_at_lock_revision(runtime, revision, || Ok(previews))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_or_duplicate_follow_ups_do_not_become_empty_or_ambiguous_lists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert!(read(&path).unwrap().is_empty());
        let item = serde_json::json!({
            "kind": "account", "target": "a".repeat(32), "message_id": "d".repeat(64)
        });
        for data in [
            serde_json::json!([item, item]),
            serde_json::json!([{"kind":"account","target":"a".repeat(32),"message_id":"0".repeat(64)}]),
            serde_json::json!([{"kind":"legacy-device","target":"a".repeat(32),"message_id":"f".repeat(64)}]),
        ] {
            config_store::write_account(&path, &data).unwrap();
            assert!(read(&path).is_err());
        }
    }
}
