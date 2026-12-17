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
// Source hints are not exports. A source can be edited after it was sent and
// must never satisfy a download, retry, preview or custody check.
#[derive(Serialize, Deserialize)]
struct Original {
    id: String,
    path: std::path::PathBuf,
    directory: bool,
    created: Option<std::time::SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl Original {
    fn inspect(id: String, path: std::path::PathBuf) -> Option<Self> {
        if !path.is_absolute() || path.to_str()?.len() > 32768 {
            return None;
        }
        let metadata = std::fs::symlink_metadata(&path).ok()?;
        if !metadata.is_file() && !metadata.is_dir() {
            return None;
        }
        Some(Self {
            id,
            path,
            directory: metadata.is_dir(),
            created: metadata.created().ok(),
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (metadata.dev(), metadata.ino())
            },
        })
    }

    fn available(&self) -> bool {
        let Some(now) = Self::inspect(self.id.clone(), self.path.clone()) else {
            return false;
        };
        #[cfg(unix)]
        if self.identity != now.identity {
            return false;
        }
        self.directory == now.directory && self.created == now.created
    }
}

const ORIGINAL_LIMIT: usize = 500;
fn originals(path: &std::path::Path) -> Result<Vec<Original>, CommandError> {
    let rows: Vec<Original> =
        config_store::read_optional_json(path, MAX_BYTES)?.unwrap_or_default();
    Ok(rows)
}

fn remember_original(
    path: &std::path::Path,
    entry: Original,
    commit: impl FnOnce(config_store::PreparedAccountWrite) -> Result<(), CommandError>,
) -> Result<Vec<String>, CommandError> {
    let mut rows = originals(path)?;
    rows.retain(|row| row.id != entry.id);
    rows.insert(0, entry);
    rows.truncate(ORIGINAL_LIMIT);
    // Leave room for pretty printing even with long, heavily escaped paths.
    let mut remaining = MAX_BYTES as usize - 2;
    for (i, row) in rows.iter().enumerate() {
        let bytes = serde_json::to_vec_pretty(row)
            .map_err(|e| CommandError::Io(e.to_string()))?
            .len()
            + 64;
        if bytes > remaining {
            rows.truncate(i);
            break;
        }
        remaining -= bytes;
    }
    commit(config_store::prepare_account_write(path, &rows)?)?;
    Ok(rows.into_iter().map(|row| row.id).collect())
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
    CheckSaved {
        scope: String,
        id: String,
        expected: String,
        recover: bool,
    },
    Original {
        scope: String,
        id: String,
        path: Option<std::path::PathBuf>,
    },
    SavedTime {
        scope: String,
        id: String,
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
pub(crate) async fn download_projection<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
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
            if let DownloadChange::SavedTime {
                scope: expected,
                id,
            } = &change
            {
                if expected != &scope || id.len() > 128 {
                    return Err(CommandError::Authorization(
                        "download profile changed".into(),
                    ));
                }
                let saved = node.download_saved_time(&owner, id)?;
                return admission
                    .checked_at_lock_revision(runtime, revision, || Ok(serde_json::json!(saved)));
            }
            if let DownloadChange::CheckSaved {
                scope: expected_scope,
                id,
                expected,
                recover,
            } = &change
            {
                if expected_scope != &scope {
                    return Err(CommandError::Authorization(
                        "download profile changed".into(),
                    ));
                }
                let file = super::parse_channel_id(id)?;
                let paths = node.download_receipts(&owner, &BTreeMap::new())?;
                if paths.get(id) != Some(expected) {
                    return Ok(serde_json::json!("changed"));
                }
                // Probe only a committed destination outside the writer and session locks.
                let present = std::path::Path::new(expected)
                    .try_exists()
                    .map_err(|e| CommandError::Io(e.to_string()))?;
                return admission.checked_at_lock_revision(runtime, revision, || {
                    let outcome = if present {
                        "present"
                    } else if !recover {
                        "missing"
                    } else if node.recover_missing_export(&owner, file, expected)? {
                        "retired"
                    } else {
                        "changed"
                    };
                    Ok(serde_json::json!(outcome))
                });
            }
            let sources = path.with_extension("originals.json");
            if let DownloadChange::Original {
                scope: expected,
                id,
                path: source,
            } = change
            {
                if expected != scope || id.is_empty() || id.len() > 128 {
                    return Err(CommandError::Authorization("invalid original scope".into()));
                }
                if let Some(source) = source {
                    use tauri::Manager;
                    let cache = handle
                        .path()
                        .app_cache_dir()
                        .map_err(|e| CommandError::Io(e.to_string()))?;
                    if source.starts_with(cache.join("pasted"))
                        || source.starts_with(crate::data_dir())
                    {
                        return Ok(serde_json::Value::Null);
                    }
                    let Some(entry) = Original::inspect(id, source) else {
                        return Ok(serde_json::Value::Null);
                    };
                    let _guard = writer()?;
                    let ids = remember_original(&sources, entry, |prepared| {
                        admission.checked_at_lock_revision(runtime, revision, || {
                            prepared.commit_durable()
                        })
                    })?;
                    return Ok(serde_json::json!(ids));
                }
                let row = originals(&sources)?
                    .into_iter()
                    .find(|row| row.id == id && row.available());
                return admission.checked_at_lock_revision(runtime, revision, || {
                    Ok(serde_json::json!(row.map(|row| row.path)))
                });
            }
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
            // Optional source hints must not prevent queue recovery.
            let original_ids: Vec<_> = originals(&sources)
                .unwrap_or_default()
                .into_iter()
                .map(|row| row.id)
                .collect();
            let response = serde_json::json!({
                "originals": original_ids,
                "scope":scope, "paths":paths, "queue":value.queue, "resumable":resumable
            });
            admission.checked_at_lock_revision(runtime, revision, || Ok(response))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_locations_survive_edits_but_never_follow_replacements() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sources.json");
        let source = dir.path().join("report");
        assert!(Original::inspect("a".into(), source.clone()).is_none());
        std::fs::write(&source, "old").unwrap();
        let remember = |id: &str, file| {
            remember_original(
                &path,
                Original::inspect(id.into(), file).unwrap(),
                config_store::PreparedAccountWrite::commit_durable,
            )
            .unwrap()
        };
        assert_eq!(remember("a", source.clone()), ["a"]);
        std::fs::write(&source, "edited").unwrap();
        assert!(originals(&path).unwrap()[0].available());
        std::fs::rename(&source, dir.path().join("moved")).unwrap();
        assert!(!originals(&path).unwrap()[0].available());
        std::fs::create_dir(&source).unwrap();
        assert!(!originals(&path).unwrap()[0].available());
        assert_eq!(remember("b", source.clone()), ["b", "a"]);
        assert!(originals(&path).unwrap()[0].available());
        assert_eq!(remember("b", source), ["b", "a"]);
    }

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
