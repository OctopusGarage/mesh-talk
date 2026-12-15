//! Device-local offline display timestamps. They confer no presence or delivery authority.
use super::valid_account;
use crate::{
    chat_commands::NodeState, commands::CommandError, config_store,
    runtime_admission::RuntimeAdmission, state::AppState,
};
use mesh_talk_core::node::DocumentConversation;
use serde::Deserialize;
use std::{collections::HashSet, path::Path, sync::Mutex};

const LIMIT: usize = 1024;
const MAX_FILE: u64 = 128 * 1024;
static WRITER: Mutex<()> = Mutex::new(());
type Rows = Vec<(String, u64)>;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Operation {
    Load,
    Import { rows: Rows },
    Observe { rows: Rows },
    Forget { id: String },
    Devices { rows: Rows },
}

fn validate(rows: &Rows, account: &str) -> Result<(), CommandError> {
    let mut ids = HashSet::new();
    if rows.len() > LIMIT
        || rows.iter().any(|(id, at)| {
            !valid_account(id) || id == account || *at == 0 || *at >= 1 << 53 || !ids.insert(id)
        })
    {
        return Err(CommandError::InvalidInput(
            "Invalid contact observation history".into(),
        ));
    }
    Ok(())
}

fn read(path: &Path, account: &str) -> Result<Option<Rows>, CommandError> {
    let rows = config_store::read_optional_json(path, MAX_FILE)?;
    if let Some(rows) = &rows {
        validate(rows, account)?;
    }
    Ok(rows)
}

fn merge(mut old: Rows, observed: Rows) -> Rows {
    let mut updated = Vec::new();
    let previous: std::collections::HashMap<_, _> = old.iter().cloned().collect();
    for (id, at) in observed {
        if previous.get(&id).is_none_or(|before| at > *before) {
            updated.push((id, at));
        }
    }
    let replaced: HashSet<_> = updated.iter().map(|(id, _)| id).collect();
    old.retain(|(id, _)| !replaced.contains(id));
    old.extend(updated);
    old.drain(..old.len().saturating_sub(LIMIT));
    old
}

// Keep the baseline for hidden siblings, or every refresh would resurrect them.
// Roster membership bounds this local display history and remains authoritative.
fn device_rows(
    old: Rows,
    observed: Rows,
    siblings: impl Iterator<Item = String>,
    now: u64,
) -> Rows {
    let history: std::collections::HashMap<_, _> = merge(old, observed).into_iter().collect();
    let mut rows: Rows = siblings
        .map(|id| {
            let at = history.get(&id).copied().unwrap_or(now).min(now);
            (id, at)
        })
        .collect();
    rows.sort_unstable();
    rows
}

fn project(
    original: &Option<Rows>,
    account: &str,
    operation: Operation,
    visible: impl Fn(&(String, u64)) -> bool,
) -> Result<(Option<Rows>, bool), CommandError> {
    let (mut rows, return_rows) = match operation {
        Operation::Devices { .. } => unreachable!("separate device history"),
        Operation::Load => (original.clone(), true),
        Operation::Import { rows } if original.is_none() => {
            validate(&rows, account)?;
            (Some(rows), true)
        }
        Operation::Import { .. } => (original.clone(), true),
        Operation::Observe { mut rows } => {
            validate(&rows, account)?;
            rows.retain(&visible);
            (
                Some(merge(
                    original.clone().ok_or_else(|| {
                        CommandError::InvalidInput("Contact observations not initialized".into())
                    })?,
                    rows,
                )),
                false,
            )
        }
        Operation::Forget { id } => {
            if !valid_account(&id) {
                return Err(CommandError::InvalidInput("Invalid contact".into()));
            }
            (
                original.clone().map(|mut rows| {
                    rows.retain(|(peer, _)| peer != &id);
                    rows
                }),
                false,
            )
        }
    };
    // Loads and imports project all rows. Checkpoints only authorize incoming
    // observations; native contact deletion already reclaims its own row.
    if return_rows && let Some(rows) = rows.as_mut() {
        rows.retain(&visible);
    }
    Ok((rows, return_rows))
}

#[tauri::command]
pub(crate) async fn contact_observations(
    owner: String,
    account: String,
    operation: Operation,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Option<Rows>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let revision = app.app_lock().authorization_revision()?;
    access_admitted(
        admission,
        revision,
        node.inner().clone(),
        owner,
        account,
        operation,
    )
    .await
}

pub(super) async fn access_admitted(
    admission: RuntimeAdmission,
    revision: u64,
    node: NodeState,
    owner: String,
    account: String,
    operation: Operation,
) -> Result<Option<Rows>, CommandError> {
    if !valid_account(&account) {
        return Err(CommandError::InvalidInput(
            "Invalid observation account".into(),
        ));
    }
    let prefix = if matches!(operation, Operation::Devices { .. }) {
        "device-last-seen"
    } else {
        "last-seen"
    };
    let path = config_store::account_path(
        &crate::data_dir(),
        &owner,
        &format!("{prefix}-{account}.json"),
    )
    .ok_or_else(|| CommandError::InvalidInput("Invalid local owner".into()))?;
    tokio::task::spawn_blocking(move || {
        let _writer = WRITER
            .lock()
            .map_err(|_| CommandError::Internal("Contact observations unavailable".into()))?;
        let guard = node.0.blocking_read();
        let rt = guard.as_ref().ok_or_else(CommandError::not_started)?;
        admission.checked_at_lock_revision(rt, revision, || {
            if rt.account_id() == account {
                Ok(())
            } else {
                Err(CommandError::Authorization(
                    "Observation account changed".into(),
                ))
            }
        })?;
        let original = read(&path, &account)?;
        let handle = rt.handle();
        let visible = |(id, _): &(String, u64)| {
            !handle
                .conversation_personal_state(&DocumentConversation::Account(id.clone()))
                .hidden
        };
        let (rows, return_rows) = if let Operation::Devices { rows } = operation {
            validate(&rows, &account)?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| CommandError::Internal(e.to_string()))?
                .as_secs();
            let siblings = handle
                .linked_devices()
                .into_iter()
                .map(|device| device.public.user_id())
                .filter(|id| id != rt.user_id());
            let next = device_rows(original.clone().unwrap_or_default(), rows, siblings, now);
            (Some(next), true)
        } else {
            project(&original, &account, operation, visible)?
        };
        let write = rows
            .as_ref()
            .filter(|next| original.as_ref() != Some(next))
            .filter(|next| original.is_some() || !next.is_empty() || prefix == "last-seen")
            .map(|next| config_store::prepare_account_write(&path, next))
            .transpose()?;
        admission.checked_at_lock_revision(rt, revision, || {
            if let Some(write) = write {
                write.commit_durable()?;
            }
            Ok(if return_rows { rows } else { None })
        })
    })
    .await
    .map_err(|_| CommandError::Internal("Contact observation worker stopped".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_history_seeds_once_and_only_advances_for_observed_siblings() {
        let siblings = || ["b", "a"].into_iter().map(String::from);
        let first = device_rows(vec![], vec![], siblings(), 10);
        let later = device_rows(first.clone(), vec![], siblings(), 300_000);
        assert_eq!(first, later);
        let live = vec![("a".into(), 2), ("b".into(), 299_999), ("other".into(), 99)];
        assert_eq!(
            device_rows(later, live, siblings(), 300_000),
            vec![("a".into(), 10), ("b".into(), 299_999)]
        );
    }

    #[test]
    fn import_load_observe_and_forget_preserve_visibility_and_initialization() {
        let account = "a".repeat(32);
        let peer = "b".repeat(32);
        let hidden = "c".repeat(32);
        let rows = vec![(peer.clone(), 7), (hidden.clone(), 8)];
        let apply = |old: &Option<Rows>, op| project(old, &account, op, |(id, _)| id != &hidden);
        assert!(apply(&None, Operation::Observe { rows: rows.clone() }).is_err());
        let initial = Some(vec![(peer.clone(), 7)]);
        assert_eq!(
            apply(&None, Operation::Import { rows: rows.clone() }).unwrap(),
            (initial.clone(), true)
        );
        assert_eq!(
            apply(&initial, Operation::Import { rows: vec![] }).unwrap(),
            (initial.clone(), true)
        );
        assert_eq!(
            apply(&Some(rows), Operation::Load).unwrap(),
            (initial.clone(), true)
        );
        let (next, returns_rows) = apply(
            &initial,
            Operation::Observe {
                rows: vec![(peer.clone(), 10), (hidden.clone(), 11)],
            },
        )
        .unwrap();
        assert!(!returns_rows);
        assert_eq!(next, Some(vec![(peer.clone(), 10)]));
        assert!(
            apply(
                &next,
                Operation::Forget {
                    id: "invalid".into()
                }
            )
            .is_err()
        );
        assert_eq!(
            apply(&next, Operation::Forget { id: peer }).unwrap(),
            (Some(vec![]), false)
        );
    }

    #[test]
    fn history_reopens_in_update_order_and_reclaims_the_oldest_observation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("last-seen.json");
        let account = "f".repeat(32);
        let id = |n: usize| format!("{n:032x}");
        let rows = (0..LIMIT).map(|i| (id(i), 10)).collect();
        let next = merge(rows, vec![(id(0), 20), (id(1), 9), (id(LIMIT), 15)]);
        assert_eq!(next.len(), LIMIT);
        assert!(!next.iter().any(|(peer, _)| peer == &id(1)));
        validate(&next, &account).unwrap();
        config_store::prepare_account_write(&path, &next)
            .unwrap()
            .commit_durable()
            .unwrap();
        assert_eq!(read(&path, &account).unwrap(), Some(next));
        assert!(validate(&vec![(account.clone(), 10)], &account).is_err());
        std::fs::write(&path, b"truncated").unwrap();
        assert!(read(&path, &account).is_err());
    }
}
