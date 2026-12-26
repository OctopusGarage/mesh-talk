//! Durable renderer ledger for one local owner, cryptographic account and installation.
use super::*;
use crate::config_store;
use std::path::{Path, PathBuf};

const MAX_UTF16_UNITS: usize = 8_000_000;
// A valid UTF-16 unit takes at most three UTF-8 bytes. The outer JSON string
// can escape each quote, backslash or whitespace character in the inner JSON.
const MAX_DISK_BYTES: u64 = (MAX_UTF16_UNITS * 3 * 2 + 2) as u64;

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
#[serde(rename_all = "camelCase")]
struct Snapshot {
    cursor: Cursor,
    ledger: BTreeMap<String, BTreeMap<String, Entry>>,
    overflow_unread: BTreeMap<String, u64>,
    unread: BTreeMap<String, u64>,
    pending_unknown_unread: BTreeMap<String, u64>,
    history_full_baselines: Vec<String>,
    reception: BTreeMap<String, Conversation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(rename = "seen")]
    _seen: bool,
    #[serde(rename = "late")]
    _late: bool,
    #[serde(default, rename = "suppressed")]
    _suppressed: bool,
    #[serde(default, rename = "mentioned")]
    _mentioned: bool,
    #[serde(default, rename = "wallClock")]
    _wall_clock: f64,
    #[serde(default, rename = "receivedAt")]
    _received_at: f64,
    #[serde(default, rename = "expiresAtMs")]
    _expires_at_ms: f64,
    #[serde(default)]
    message_aliases: Vec<String>,
    #[serde(default, rename = "receivedVia", deserialize_with = "present")]
    _received_via: Option<mesh_talk_core::node::ReceivedVia>,
    #[serde(default, deserialize_with = "present")]
    arrival_kind: Option<String>,
}

// Missing optional properties are compatible with earlier snapshots. An explicit
// null has a different type and must not be admitted as a valid renderer field.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Conversation {
    phase: String,
    received: u64,
    #[serde(default)]
    batch_id: String,
    #[serde(default, rename = "checkedAt")]
    _checked_at: f64,
    #[serde(default, rename = "processing")]
    _processing: bool,
}

fn identifier(value: &str) -> bool {
    value.encode_utf16().take(201).count() <= 200
}
const SAFE_INTEGER: u64 = (1 << 53) - 1;
fn counts(rows: &BTreeMap<String, u64>, limit: usize) -> bool {
    rows.len() <= limit
        && rows
            .iter()
            .all(|(id, n)| !id.is_empty() && identifier(id) && *n <= SAFE_INTEGER)
}

fn validated_cursor(encoded: &str) -> Result<Cursor, CommandError> {
    if encoded.len() > MAX_UTF16_UNITS
        && encoded.encode_utf16().take(MAX_UTF16_UNITS + 1).count() > MAX_UTF16_UNITS
    {
        return Err(invalid("reception snapshot exceeds budget"));
    }
    let snapshot: Snapshot =
        serde_json::from_str(encoded).map_err(|_| invalid("invalid reception snapshot"))?;
    let canonical = Cursor::from(snapshot.cursor.core()?);
    let valid = canonical == snapshot.cursor
        && counts(&snapshot.unread, 4096)
        && counts(&snapshot.overflow_unread, 4096)
        && counts(&snapshot.pending_unknown_unread, 256)
        && snapshot.history_full_baselines.len() <= 4096
        && snapshot
            .history_full_baselines
            .iter()
            .all(|id| identifier(id))
        && snapshot.reception.len() <= 4096
        && snapshot.reception.iter().all(|(id, row)| {
            identifier(id)
                && identifier(&row.batch_id)
                && row.received <= SAFE_INTEGER
                && matches!(row.phase.as_str(), "idle" | "catching_up" | "waiting")
        })
        && snapshot.ledger.len() <= 64
        && snapshot.ledger.values().map(BTreeMap::len).sum::<usize>() <= 8192
        && snapshot.ledger.iter().all(|(id, rows)| {
            identifier(id)
                && rows.len() <= 1024
                && rows.iter().all(|(id, row)| {
                    identifier(id)
                        && row.message_aliases.len() <= 64
                        && row.message_aliases.iter().all(|id| identifier(id))
                        && matches!(
                            row.arrival_kind.as_deref(),
                            None | Some("live" | "catch_up" | "history_sync")
                        )
                })
        });
    if !valid {
        return Err(invalid("invalid reception snapshot"));
    }
    Ok(canonical)
}

fn load(path: &Path) -> Result<Option<String>, CommandError> {
    config_store::read_optional_json(path, MAX_DISK_BYTES)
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
    let (value, cursor) = tokio::task::spawn_blocking(move || {
        let value = load(&path)?;
        let cursor = value.as_deref().map(validated_cursor).transpose()?;
        Ok::<_, CommandError>((value, cursor))
    })
    .await
    .map_err(|_| invalid("snapshot read terminated"))??;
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
    // Staging needs only the published installation identity. Do not queue
    // a second runtime read behind a writer just to derive a profile path.
    // The single live admission below revalidates scope and range at commit.
    let identity = node
        .startup_identity(app.session(), admission.lease(), app.app_lock())?
        .ok_or_else(stale)?;
    if !identity.matches_reception(
        &scope.owner,
        &scope.account_id,
        &scope.device_id,
        &scope.runtime_id,
    ) {
        return Err(stale());
    }
    let path = path(&scope)?;
    let (cursor, prepared) = tokio::task::spawn_blocking(move || {
        let cursor = validated_cursor(&encoded)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_disk_snapshot_is_rejected_before_decoding() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_DISK_BYTES + 1).unwrap();
        assert!(matches!(
            load(file.path()),
            Err(CommandError::InvalidInput(_))
        ));
    }
}
