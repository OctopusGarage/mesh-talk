//! Session- and account-bound access to private synchronized documents.
use crate::{
    chat_commands::NodeState, commands::CommandError, runtime_admission::RuntimeAdmission,
    state::AppState,
};
use base64::Engine;
use mesh_talk_core::node::{
    AccountDocumentDomain, AccountDocumentKey, AccountDocumentMeta, AccountDocumentPage,
    DocumentConversation, DocumentVersion, NodeRuntime,
};

fn account(runtime: &NodeRuntime, expected: &str) -> Result<(), CommandError> {
    if runtime.account_id() != expected {
        return Err(CommandError::Authorization(
            "account changed during document operation".into(),
        ));
    }
    Ok(())
}

fn editable(key: &AccountDocumentKey) -> Result<(), CommandError> {
    generic_access(key.domain())?;
    if matches!(
        key,
        AccountDocumentKey::DmReaction { .. }
            | AccountDocumentKey::DmRecall { .. }
            | AccountDocumentKey::ChannelCustody { .. }
            | AccountDocumentKey::GroupInventory { .. }
            | AccountDocumentKey::DeviceHostname { .. }
            | AccountDocumentKey::PublicProfile { .. }
            | AccountDocumentKey::GroupActivity { .. }
    ) {
        return Err(CommandError::Authorization(
            "account controls require verified event ingestion".into(),
        ));
    }
    Ok(())
}

/// Group execution state is consumed through typed access/status adapters.
/// Generic document responses must never expose private operation payloads or
/// permit writes that bypass the core's signed control ingestion.
fn generic_access(domain: AccountDocumentDomain) -> Result<(), CommandError> {
    if matches!(
        domain,
        AccountDocumentDomain::GroupControl
            | AccountDocumentDomain::DeviceInfo
            | AccountDocumentDomain::RecallAgreement
            | AccountDocumentDomain::PublicProfile
            | AccountDocumentDomain::GroupActivity
    ) {
        return Err(CommandError::Authorization(
            "account metadata requires its typed interface".into(),
        ));
    }
    Ok(())
}

/// Only the explicit kept-source action attributes retained controls to this account.
#[tauri::command]
pub async fn publish_legacy_account_controls(
    owner: String,
    expected_account: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    admission
        .blocking(move |runtime, _| {
            account(runtime, &expected_account)?;
            runtime
                .handle()
                .publish_legacy_account_controls()
                .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn get_account_documents(
    owner: String,
    expected_account: String,
    domain: AccountDocumentDomain,
    after: Option<AccountDocumentKey>,
    limit: usize,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<AccountDocumentPage, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    generic_access(domain)?;
    admission
        .with_runtime(move |runtime| {
            account(runtime, &expected_account)?;
            runtime
                .handle()
                .account_documents(domain, after.as_ref(), limit)
                .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn get_account_document_meta(
    owner: String,
    expected_account: String,
    key: AccountDocumentKey,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Option<AccountDocumentMeta>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    generic_access(key.domain())?;
    admission
        .with_runtime(move |runtime| {
            account(runtime, &expected_account)?;
            Ok(runtime.handle().account_document_meta(&key))
        })
        .await
}

#[tauri::command]
pub async fn read_account_document(
    owner: String,
    expected_account: String,
    key: AccountDocumentKey,
    expected: DocumentVersion,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<tauri::ipc::Response, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    generic_access(key.domain())?;
    let read_account = expected_account.clone();
    let read_key = key.clone();
    let read_version = expected.clone();
    let (bytes, family) = admission
        .clone()
        .blocking(move |runtime, _| {
            account(runtime, &read_account)?;
            let document = runtime
                .handle()
                .account_document(&read_key)?
                .ok_or_else(|| CommandError::InvalidInput("document unavailable".into()))?;
            if document.meta.version() != read_version {
                return Err(CommandError::InvalidInput(
                    "document version changed".into(),
                ));
            }
            let mut family = Vec::new();
            let bytes = if let AccountDocumentKey::PrivateNote { note_id, .. } = &read_key {
                let handle = runtime.handle();
                family = handle.private_note_versions(note_id);
                note_preview(
                    document.payload(),
                    &document.meta.writer_device,
                    &family,
                    |version| {
                        let other = AccountDocumentKey::PrivateNote {
                            note_id: note_id.clone(),
                            source_device: version.writer_device.clone(),
                        };
                        let sibling = handle
                            .account_document(&other)?
                            .ok_or_else(|| CommandError::InvalidInput("note changed".into()))?;
                        if &sibling.meta.version() != version {
                            return Err(CommandError::InvalidInput("note changed".into()));
                        }
                        let payload: serde_json::Value = serde_json::from_slice(sibling.payload())
                            .map_err(|_| CommandError::Validation("invalid note".into()))?;
                        Ok(payload["protected"] == true)
                    },
                )?
            } else {
                document.payload().to_vec()
            };
            Ok((zeroize::Zeroizing::new(bytes), family))
        })
        .await?;
    admission
        .with_runtime(move |runtime| {
            account(runtime, &expected_account)?;
            if let AccountDocumentKey::PrivateNote { note_id, .. } = &key
                && runtime.handle().private_note_versions(note_id) != family
            {
                return Err(CommandError::InvalidInput("note changed".into()));
            }
            let current = runtime.handle().account_document_meta(&key);
            if current.is_none_or(|meta| meta.tombstone || meta.version() != expected) {
                return Err(CommandError::InvalidInput(
                    "document version changed".into(),
                ));
            }
            Ok(tauri::ipc::Response::new(bytes.to_vec()))
        })
        .await
}

#[tauri::command]
pub async fn put_account_document(
    owner: String,
    expected_account: String,
    key: AccountDocumentKey,
    payload_base64: String,
    expected: Option<DocumentVersion>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<AccountDocumentMeta, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    editable(&key)?;
    // Bound before allocating the decoded payload. Core enforces tighter domain limits.
    if payload_base64.len() > 16 * 1024 * 1024 {
        return Err(CommandError::Validation(
            "document exceeds the transfer limit".into(),
        ));
    }
    let payload = zeroize::Zeroizing::new(
        base64::engine::general_purpose::STANDARD
            .decode(payload_base64.as_bytes())
            .map_err(|_| CommandError::Validation("invalid document encoding".into()))?,
    );
    admission
        .blocking(move |runtime, _| {
            account(runtime, &expected_account)?;
            runtime
                .handle()
                .put_account_document_if(key, payload.to_vec(), expected, |commit| commit())
                .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn remove_account_document(
    owner: String,
    expected_account: String,
    key: AccountDocumentKey,
    expected: Option<DocumentVersion>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<AccountDocumentMeta, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    editable(&key)?;
    admission
        .blocking(move |runtime, _| {
            account(runtime, &expected_account)?;
            runtime
                .handle()
                .remove_account_document_if(key, expected, |commit| commit())
                .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn mark_account_message_seen(
    owner: String,
    expected_account: String,
    conversation: DocumentConversation,
    message_id: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<AccountDocumentMeta, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    admission
        .blocking(move |runtime, _| {
            account(runtime, &expected_account)?;
            runtime
                .handle()
                .mark_account_message_seen_if(conversation, message_id, |commit| commit())
                .map_err(CommandError::from)
        })
        .await
}

// The ordinary document API is also the notebook index. Never return protected
// text to it, including when the caller already knows a key and its exact hash.
fn note_preview(
    bytes: &[u8],
    writer: &str,
    family: &[DocumentVersion],
    is_protected: impl Fn(&DocumentVersion) -> Result<bool, CommandError>,
) -> Result<Vec<u8>, CommandError> {
    let invalid = || CommandError::Validation("invalid note".into());
    let note: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if !matches!(
        note.get("protected"),
        None | Some(serde_json::Value::Bool(_))
    ) {
        return Err(invalid());
    }
    let mut hide = note["protected"] == true;
    // A deliberate removal acknowledges the protected revisions it supersedes.
    // Concurrent protection still applies to an ordinary writer's version.
    for version in family {
        if hide {
            break;
        }
        if version.writer_device != writer
            && note["clock"][version.writer_device.as_str()]
                .as_u64()
                .unwrap_or_default()
                < version.revision
        {
            hide = is_protected(version)?;
        }
    }
    if !hide {
        return Ok(bytes.to_vec());
    }
    serde_json::to_vec(&serde_json::json!({
        "protected": true, "title": "", "body": "", "state":note["state"],
        "updated":note["updated"], "pinned":note["pinned"], "clock":note["clock"]
    }))
    .map_err(|_| invalid())
}

// One identity proof covers only the requested revisions of one note. An empty
// selection verifies access to a renderer-only interrupted draft.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn reveal_private_note(
    owner: String,
    expected_account: String,
    note_id: String,
    versions: Vec<DocumentVersion>,
    family: Vec<DocumentVersion>,
    password: Option<String>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Vec<serde_json::Value>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let mut writers = std::collections::HashSet::new();
    if family.len() > 256
        || versions.len() > family.len()
        || note_id.len() != 32
        || !note_id.bytes().all(|b| b.is_ascii_hexdigit())
        || versions
            .iter()
            .any(|v| !writers.insert(v.writer_device.clone()) || !family.contains(v))
    {
        return Err(CommandError::Validation("invalid note selection".into()));
    }
    let requested_id = note_id.clone();
    let check_family = move |runtime: &NodeRuntime| {
        account(runtime, &expected_account)?;
        if !family.is_empty() && runtime.handle().private_note_versions(&note_id) != family {
            return Err(CommandError::InvalidInput("note changed".into()));
        }
        Ok(())
    };
    admission.with_runtime(&check_family).await?;
    let admission = admission
        .verify_identity(password, "view a protected Mesh-Talk note")
        .await?;
    admission
        .blocking_at_commit(move |runtime, authority, revision| {
            check_family(runtime)?;
            let mut result = Vec::with_capacity(versions.len());

            for version in &versions {
                let key = AccountDocumentKey::PrivateNote {
                    note_id: requested_id.clone(),
                    source_device: version.writer_device.clone(),
                };
                let doc = runtime
                    .handle()
                    .account_document(&key)?
                    .ok_or_else(|| CommandError::InvalidInput("note unavailable".into()))?;
                if &doc.meta.version() != version {
                    return Err(CommandError::InvalidInput("note changed".into()));
                }
                result.push(
                    serde_json::from_slice(doc.payload())
                        .map_err(|_| CommandError::Validation("invalid note".into()))?,
                );
            }
            authority.checked_at_lock_revision(runtime, revision, || {
                check_family(runtime)?;
                Ok(result)
            })
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_note_index_redacts_protected_content_only() {
        let preview_bytes = |bytes: &[u8]| note_preview(bytes, "a", &[], |_| unreachable!());
        let plain = br#"{"title":"work","body":"secret"}"#;
        assert_eq!(preview_bytes(plain).unwrap(), plain);
        let sibling = DocumentVersion {
            writer_device: "b".into(),
            revision: 2,
            content_hash: [1; 32],
        };
        let mixed = note_preview(plain, "a", std::slice::from_ref(&sibling), |_| Ok(true)).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&mixed).unwrap()["body"],
            ""
        );
        let removed = br#"{"clock":{"b":2},"title":"work","body":"open"}"#;
        assert_eq!(
            note_preview(removed, "a", &[sibling], |_| unreachable!()).unwrap(),
            removed
        );
        let protected=br#"{"protected":true,"title":"work","body":"secret","state":"trash","clock":{"a":2},"pinned":true,"updated":1}"#;
        let preview: serde_json::Value =
            serde_json::from_slice(&preview_bytes(protected).unwrap()).unwrap();
        assert_eq!(preview["title"], "");
        assert_eq!(preview["body"], "");
        assert_eq!(preview["clock"]["a"], 2);
        assert_eq!(preview["state"], "trash");
        assert_eq!(preview["protected"], true);
        assert!(preview_bytes(br#"{"protected":1}"#).is_err());
    }
}
