//! Durable renderer ledger for one local owner, cryptographic account and installation.
use super::*;
use crate::config_store;
use std::path::{Path, PathBuf};
const MAX_BYTES: usize = 32_000_000;

fn path(scope: &Scope) -> Result<PathBuf, CommandError> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(scope.account_id.as_bytes());
    hash.update([0]);
    hash.update(scope.device_id.as_bytes());
    let name = format!("reception-{}.json", hex::encode(hash.finalize()));
    config_store::account_path(&crate::data_dir(), &scope.owner, &name).ok_or_else(stale)
}

#[derive(Deserialize)]
struct Header {
    cursor: Cursor,
}

fn header(encoded: &str) -> Result<Cursor, CommandError> {
    if encoded.len() > MAX_BYTES {
        return Err(invalid("reception snapshot exceeds budget"));
    }
    serde_json::from_str::<Header>(encoded)
        .map(|header| header.cursor)
        .map_err(|_| invalid("invalid reception snapshot"))
}

fn load(path: &Path) -> Result<Option<String>, CommandError> {
    match std::fs::File::open(path) {
        Ok(file) => serde_json::from_reader(std::io::BufReader::new(file))
            .map(Some)
            .map_err(|e| CommandError::Io(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(CommandError::Io(e.to_string())),
    }
}

#[tauri::command]
pub(crate) async fn load_reception_snapshot(
    scope: Scope,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
    state: tauri::State<'_, ReceptionHostState>,
) -> Result<Option<String>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &scope.owner)?;
    let node = node.inner().clone();
    let state = state.inner().clone();
    let path = admission
        .with_runtime(|rt| {
            require_scope(&node, &admission, rt, &scope)?;
            path(&scope)
        })
        .await?;
    let value = tokio::task::spawn_blocking(move || load(&path))
        .await
        .map_err(|_| invalid("snapshot read terminated"))??;
    let cursor = value.as_deref().map(header).transpose()?;
    admission
        .blocking(move |runtime, admission| {
            require_scope(&node, admission, runtime, &scope)?;
            let mut guard = state
                .0
                .lock()
                .map_err(|_| invalid("reception host unavailable"))?;
            let delivery = guard
                .as_mut()
                .filter(|d| d.gate.scope == scope)
                .ok_or_else(stale)?;
            // A delayed load cannot replace a prefix committed by a concurrent writer.
            if delivery.saved_cursor.is_some() && cursor != delivery.saved_cursor {
                return Err(invalid("snapshot changed during read"));
            }
            delivery.saved_cursor = cursor;
            Ok(value)
        })
        .await
}

#[tauri::command]
pub(crate) async fn save_reception_snapshot(
    scope: Scope,
    encoded: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
    state: tauri::State<'_, ReceptionHostState>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &scope.owner)?;
    let node = node.inner().clone();
    let state = state.inner().clone();
    let path = admission
        .with_runtime(|rt| {
            require_scope(&node, &admission, rt, &scope)?;
            path(&scope)
        })
        .await?;
    let (cursor, prepared) = tokio::task::spawn_blocking(move || {
        let cursor = header(&encoded)?;
        cursor.core()?;
        Ok::<_, CommandError>((
            cursor,
            config_store::prepare_account_write(&path, &encoded)?,
        ))
    })
    .await
    .map_err(|_| invalid("snapshot staging terminated"))??;
    admission
        .blocking(move |runtime, admission| {
            require_scope(&node, admission, runtime, &scope)?;
            let handle = runtime.handle();
            let committed = handle.reception_resume(ReceptionConsumer::Desktop)?;
            let head = handle.reception_head()?;
            let mut guard = state
                .0
                .lock()
                .map_err(|_| invalid("reception host unavailable"))?;
            let delivery = guard
                .as_mut()
                .filter(|d| d.gate.scope == scope)
                .ok_or_else(stale)?;
            let core = cursor.core()?;
            if delivery
                .saved_cursor
                .as_ref()
                .map(Cursor::core)
                .transpose()?
                .is_some_and(|saved| saved.epoch == core.epoch && saved.sequence > core.sequence)
                || core.epoch != committed.epoch
                || core.sequence < committed.sequence
                || core.sequence > head.sequence
            {
                return Err(invalid("snapshot cursor outside retained reception range"));
            }
            prepared.commit_durable()?;
            delivery.saved_cursor = Some(cursor);
            Ok(())
        })
        .await
}
