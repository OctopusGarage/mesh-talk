//! Device-local saved locations and the automatic export resume queue.
use super::NodeState;
use crate::{
    commands::CommandError, config_store, runtime_admission::RuntimeAdmission, state::AppState,
};
use mesh_talk_core::node::{ManualExportDestination, ManualExportSource};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_BYTES: u64 = 4 * 1024 * 1024;
#[derive(Deserialize, Serialize, Default)]
pub(crate) struct DownloadProjection {
    paths: BTreeMap<String, String>,
    queue: Vec<serde_json::Value>,
}
impl DownloadProjection {
    fn validate(&self) -> Result<(), CommandError> {
        if self.paths.len() > 500
            || self.queue.len() > 4096
            || self
                .paths
                .iter()
                .any(|(id, p)| id.is_empty() || id.len() > 128 || p.is_empty() || p.len() > 32768)
            || self.queue.iter().any(|v| {
                v.get("fileConv")
                    .and_then(|id| id.as_str())
                    .is_none_or(|id| id.is_empty() || id.len() > 128)
                    || v.get("protection").is_some_and(|p| !p.is_null())
                    || !["name", "mime", "fromName"]
                        .iter()
                        .all(|k| v[k].is_string())
                    || !v["size"].is_u64()
                    || !v["media"].is_boolean()
            })
            || serde_json::to_vec_pretty(self)
                .map_err(|e| CommandError::Io(e.to_string()))?
                .len() as u64
                > MAX_BYTES
        {
            return Err(CommandError::InvalidInput(
                "invalid download projection or capacity exceeded".into(),
            ));
        }
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum DownloadChange {
    Open {
        scope: Option<String>,
        legacy: Option<DownloadProjection>,
    },
    Queue {
        scope: String,
        queue: Vec<serde_json::Value>,
    },
    Receipts {
        scope: String,
    },
}
fn load(path: &std::path::Path) -> Result<Option<DownloadProjection>, CommandError> {
    let value: Option<DownloadProjection> = config_store::read_optional_json(path, MAX_BYTES)?;
    if let Some(value) = &value {
        value.validate()?;
    }
    Ok(value)
}

fn apply_authorized(
    path: &std::path::Path,
    scope: &str,
    change: DownloadChange,
    commit: impl FnOnce(config_store::PreparedAccountWrite) -> Result<(), CommandError>,
) -> Result<Option<DownloadProjection>, CommandError> {
    let existing = load(path)?;
    let (value, open) = match change {
        DownloadChange::Open {
            legacy,
            scope: expected,
        } if legacy.is_none() || expected.as_deref() == Some(scope) => match (existing, legacy) {
            (None, Some(legacy)) => (legacy, true),
            (existing, _) => return Ok(existing),
        },
        DownloadChange::Queue {
            scope: expected,
            queue,
        } if expected == scope => {
            let mut value =
                existing.ok_or_else(|| CommandError::Io("download projection missing".into()))?;
            value.queue = queue;
            (value, false)
        }
        _ => {
            return Err(CommandError::Authorization(
                "download profile changed".into(),
            ));
        }
    };
    value.validate()?;
    commit(config_store::prepare_account_write(path, &value)?)?;
    Ok(open.then_some(value))
}

pub(crate) async fn save_manual_export(
    admission: RuntimeAdmission,
    source: ManualExportSource,
    destination: ManualExportDestination<'_>,
    progress: impl FnMut(mesh_talk_core::node::FileProgress) + Send + 'static,
) -> Result<String, CommandError> {
    let (path, to_directory) = match destination {
        ManualExportDestination::SelectedFile(path) => (path.to_owned(), false),
        ManualExportDestination::Directory(path) => (path.to_owned(), true),
    };
    admission
        .blocking_at_commit(move |runtime, admission, revision| {
            let path = runtime.handle().save_manual_export_if(
                admission.lease().owner(),
                source,
                if to_directory {
                    ManualExportDestination::Directory(&path)
                } else {
                    ManualExportDestination::SelectedFile(&path)
                },
                progress,
                |commit| admission.authorize_at_lock_revision(runtime, revision, commit),
            )?;
            admission.checked_at_lock_revision(runtime, revision, || {
                Ok(path.to_string_lossy().into_owned())
            })
        })
        .await
}

pub(super) fn scope(runtime: &mesh_talk_core::node::NodeRuntime) -> String {
    format!("{}-{}", runtime.account_id(), runtime.user_id())
}

#[tauri::command]
pub(crate) async fn download_projection(
    owner: String,
    change: DownloadChange,
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
) -> Result<serde_json::Value, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    admission
        .blocking_at_commit(move |runtime, admission, revision| {
            let scope = scope(runtime);
            let name = format!("downloads-{scope}.json");
            let path = config_store::account_path(&crate::data_dir(), &owner, &name)
                .ok_or_else(|| CommandError::InvalidInput("invalid download profile".into()))?;
            let node = runtime.handle();
            static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let writer = || {
                WRITER
                    .lock()
                    .map_err(|_| CommandError::Internal("download writer unavailable".into()))
            };
            let guard = writer()?;
            let committed_paths = |legacy: &BTreeMap<String, String>| {
                admission.checked_at_lock_revision(runtime, revision, || {
                    let paths = node.download_receipts(&owner, legacy)?;
                    node.acknowledge_download_paths(&owner, &paths)?;
                    Ok(paths)
                })
            };
            if let DownloadChange::Receipts { scope: expected } = &change {
                if expected != &scope {
                    return Err(CommandError::Authorization(
                        "download profile changed".into(),
                    ));
                }
                let value = load(&path)?
                    .ok_or_else(|| CommandError::Io("download projection missing".into()))?;
                let paths = committed_paths(&value.paths)?;
                return admission
                    .checked_at_lock_revision(runtime, revision, || Ok(serde_json::json!(paths)));
            }
            let opening = matches!(&change, DownloadChange::Open { .. });
            let value = apply_authorized(&path, &scope, change, |prepared| {
                admission.checked_at_lock_revision(runtime, revision, || prepared.commit_durable())
            })?;
            let Some(mut value) = value else {
                return if opening {
                    admission.checked_at_lock_revision(runtime, revision, || {
                        Ok(serde_json::json!({"scope":scope,"missing":true}))
                    })
                } else {
                    Ok(serde_json::Value::Null)
                };
            };
            // Only an effective Open reaches this point. Hash staged exports
            // without the session, projection writer or a SQLite transaction.
            drop(guard);
            node.recover_manual_exports_if(&owner, |commit| {
                admission.authorize_at_lock_revision(runtime, revision, commit)
            })?;
            let paths = committed_paths(&value.paths)?;
            if !value.paths.is_empty() {
                // A queue change can commit during recovery. Clear the migration
                // input from the current record, preserving the intervening queue.
                let _guard = writer()?;
                value = load(&path)?
                    .ok_or_else(|| CommandError::Io("download projection missing".into()))?;
                if !value.paths.is_empty() {
                    value.paths.clear();
                    let prepared = config_store::prepare_account_write(&path, &value)?;
                    admission.checked_at_lock_revision(runtime, revision, || {
                        prepared.commit_durable()
                    })?;
                }
            }
            let ids = value
                .queue
                .iter()
                .filter_map(|v| v["fileConv"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            let resumable = node.journaled_downloads(&owner, &ids)?;
            let response = serde_json::json!({
                "scope":scope, "paths":paths, "queue":value.queue, "resumable":resumable
            });
            admission.checked_at_lock_revision(runtime, revision, || Ok(response))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn apply(
        path: &std::path::Path,
        scope: &str,
        change: DownloadChange,
    ) -> Result<Option<DownloadProjection>, CommandError> {
        apply_authorized(
            path,
            scope,
            change,
            config_store::PreparedAccountWrite::commit_durable,
        )
    }
    #[test]
    fn download_projection_migration_keeps_committed_state_and_rejects_foreign_or_invalid_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("downloads.json");
        assert!(
            apply(
                &path,
                "a",
                DownloadChange::Open {
                    legacy: None,
                    scope: None
                }
            )
            .unwrap()
            .is_none()
        );
        let mut legacy = DownloadProjection::default();
        legacy.paths.insert("file".into(), "/saved/original".into());
        apply(
            &path,
            "a",
            DownloadChange::Open {
                scope: Some("a".into()),
                legacy: Some(legacy),
            },
        )
        .unwrap();
        assert!(
            apply(
                &path,
                "a",
                DownloadChange::Queue {
                    scope: "b".into(),
                    queue: Vec::new()
                }
            )
            .is_err()
        );
        assert!(
            apply(
                &path,
                "a",
                DownloadChange::Queue {
                    scope: "a".into(),
                    queue: vec![serde_json::json!({"fileConv":"invalid"})]
                }
            )
            .is_err()
        );
        assert_eq!(
            apply(
                &path,
                "a",
                DownloadChange::Open {
                    scope: Some("a".into()),
                    legacy: Some(DownloadProjection::default())
                }
            )
            .unwrap()
            .unwrap()
            .paths["file"],
            "/saved/original"
        );
        std::fs::write(&path, b"partial").unwrap();
        assert!(
            apply(
                &path,
                "a",
                DownloadChange::Open {
                    scope: Some("a".into()),
                    legacy: Some(DownloadProjection::default())
                }
            )
            .is_err()
        );
        assert_eq!(std::fs::read(path).unwrap(), b"partial");
    }
}
