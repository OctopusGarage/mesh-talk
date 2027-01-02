mod phone_certificate;
use super::{NodeState, PeerInfo};
use crate::{commands::CommandError, runtime_admission::RuntimeAdmission, state::AppState};
use serde::Serialize;

#[tauri::command]
pub async fn my_id(state: tauri::State<'_, NodeState>) -> Result<String, CommandError> {
    let guard = state.0.read().await;
    let rt = guard.as_ref().ok_or_else(CommandError::not_started)?;
    Ok(rt.user_id().to_string())
}

#[tauri::command]
pub async fn list_peers(state: tauri::State<'_, NodeState>) -> Result<Vec<PeerInfo>, CommandError> {
    list_peers_with_snapshot(&state, |node| async move {
        node.cached_peer_snapshot_async().await
    })
    .await
}

async fn list_peers_with_snapshot<F, Fut>(
    state: &NodeState,
    snapshot: F,
) -> Result<Vec<PeerInfo>, CommandError>
where
    F: FnOnce(std::sync::Arc<mesh_talk_core::node::Node>) -> Fut,
    Fut: std::future::Future<
            Output = std::io::Result<Vec<mesh_talk_core::discovery::roster::PeerRecord>>,
        >,
{
    let node = {
        let guard = state.0.read().await;
        let rt = guard.as_ref().ok_or_else(CommandError::not_started)?;
        if !rt.discovery_available() {
            return Err(CommandError::Internal("discovery unavailable".into()));
        }
        rt.handle()
    };
    // Core owns the blocking persistence and its retirement permit. The runtime
    // slot stays available for installation and unrelated session operations.
    let peers = snapshot(node.clone())
        .await
        .map_err(|error| CommandError::Io(error.to_string()))?;
    let guard = state.0.read().await;
    let rt = guard.as_ref().ok_or_else(CommandError::not_started)?;
    if !rt.discovery_available() || !std::sync::Arc::ptr_eq(&rt.handle(), &node) {
        return Err(CommandError::not_started());
    }
    Ok(peers
        .into_iter()
        .map(|peer| PeerInfo::for_node(&node, peer))
        .collect())
}

#[tauri::command]
pub async fn account_id(state: tauri::State<'_, NodeState>) -> Result<String, CommandError> {
    let guard = state.0.read().await;
    let rt = guard.as_ref().ok_or_else(CommandError::not_started)?;
    Ok(rt.account_id().to_string())
}

/// Publish (or clear) this user's OWN avatar to peers as a signed profile. Called by the
/// frontend when the user sets/removes their own photo (the local `avatars.json` mirror is
/// still written by `set_avatar` so the override-precedence logic is unchanged). `avatar`
/// is the small data-URL string; `None` clears it (propagates a "no avatar"). The node
/// bounds the size and signs it with the account key.
#[tauri::command]
pub async fn publish_avatar(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    expected_account: String,
    avatar: Option<String>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let node = runtime.handle();
                node.set_avatar_if(avatar.map(|s| s.into_bytes()), |commit| {
                    admission.authorize_accept(runtime, &mut || {
                        if runtime.account_id() != expected_account {
                            return Err(mesh_talk_core::node::NodeError::Authorization(
                                "avatar account changed".into(),
                            ));
                        }
                        commit()
                    })
                })
                .await
                .map_err(CommandError::from)
            })
        })
        .await
}

/// One current signed avatar, including a clear tombstone, under the same
/// owner admission as profile edits. No whole-profile map crosses IPC.
#[tauri::command]
pub async fn peer_profile_avatar(
    app: tauri::State<'_, crate::state::AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    account_id: String,
) -> Result<Option<crate::events::ProfileReceivedEvent>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    if account_id.len() != 32 || hex::decode(&account_id).is_err() {
        return Err(CommandError::Validation("invalid mesh account ID".into()));
    }
    admission
        .blocking(move |runtime, _| {
            Ok(runtime
                .handle()
                .current_profile(&account_id)?
                .map(|profile| crate::events::ProfileReceivedEvent {
                    account_id: profile.account_id,
                    avatar: profile
                        .avatar
                        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
                }))
        })
        .await
}

async fn prepare_linking_sync(
    admission: &RuntimeAdmission,
    sync_all: Option<bool>,
) -> Result<(), CommandError> {
    if sync_all == Some(true) {
        admission
            .with_runtime(|runtime| {
                use mesh_talk_core::node::SyncCategory;
                let node = runtime.handle();
                for category in [
                    SyncCategory::History,
                    SyncCategory::Attachments,
                    SyncCategory::Profile,
                    SyncCategory::Appearance,
                    SyncCategory::Contacts,
                ] {
                    node.set_device_sync_category(category, true)?;
                }
                Ok(())
            })
            .await?;
    }
    Ok(())
}

// Each command gets a separate renderer channel. A canceled, burned or
// replaced invitation drops the sender, and never reports consumption.
fn forward_invitation_end(
    receipt: tokio::sync::oneshot::Receiver<()>,
    channel: Option<tauri::ipc::Channel<bool>>,
) {
    let Some(channel) = channel else { return };
    tauri::async_runtime::spawn(async move {
        // Bound a missing renderer's lifetime even if it never asks to stop.
        if let Ok(result) =
            tokio::time::timeout(mesh_talk_core::node::Node::INVITATION_LIFETIME, receipt).await
        {
            // A dropped sender invalidates the QR without authorizing a device.
            let _ = channel.send(result.is_ok());
        }
    });
}

#[tauri::command]
pub async fn start_phone_linking<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    on_invitation_end: Option<tauri::ipc::JavaScriptChannelId>,
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    password: Option<String>,
    include_origins: Option<bool>,
) -> Result<serde_json::Value, CommandError> {
    let channel = on_invitation_end.map(|id| id.channel_on(webview));
    let admission = RuntimeAdmission::capture_current(&app, &state)?
        .verify_identity(password, "link a phone to Mesh Talk")
        .await?;
    let unavailable = || {
        CommandError::Validation(
            "Phone gateway unavailable. Configure the desktop HTTPS gateway first.".into(),
        )
    };
    let gateway = admission
        .with_runtime(|rt| rt.phone_gateway_origin().ok_or_else(unavailable))
        .await?;
    // No session guard across network I/O. Start the invitation lifetime only afterwards.
    let hint = phone_certificate::inspect(&gateway).await;
    admission
        .with_runtime(|rt| {
            if rt.phone_gateway_origin().as_ref() != Some(&gateway) {
                return Err(unavailable());
            }
            let (invitation, receipt) = rt.issue_phone_invitation().ok_or_else(unavailable)?;
            forward_invitation_end(receipt, channel);
            let mut url = format!("{invitation}&tls={hint}");
            if let Some(root) = rt.phone_gateway_root() {
                use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
                use sha2::{Digest, Sha256};
                let fingerprint = hex::encode(Sha256::digest(&root));
                url.push_str(&format!(
                    "&ca={fingerprint}.{}",
                    URL_SAFE_NO_PAD.encode(&root)
                ));
            }
            // Only offer the origins actually accepted by this listener, never
            // an unsaved draft or a configuration waiting for restart.
            if include_origins == Some(true) {
                let (_, origins) = rt.phone_gateway_configuration().ok_or_else(unavailable)?;
                Ok(serde_json::json!({"url": url, "origins": origins.split(',').collect::<Vec<_>>() }))
            } else {
                Ok(url.into())
            }
        })
        .await
}

// The WebView can answer only its own preparation request. It never holds
// an authorization token or a pairing code while snapshots are being saved.
struct LinkingPreparation(tokio::sync::oneshot::Sender<bool>);
impl tauri::Resource for LinkingPreparation {}

fn consume_preparation(table: &mut tauri::ResourceTable, request: u32, ready: bool) -> bool {
    table
        .take::<LinkingPreparation>(request)
        .ok()
        .and_then(std::sync::Arc::into_inner)
        .is_some_and(|slot| slot.0.send(ready).is_ok())
}

#[tauri::command]
pub fn finish_linking_preparation<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    request: u32,
    ready: bool,
) -> bool {
    use tauri::Manager;
    consume_preparation(&mut webview.resources_table(), request, ready)
}

async fn await_linking_preparation<R: tauri::Runtime>(
    webview: &tauri::Webview<R>,
    channel: tauri::ipc::Channel<u32>,
) -> Result<(), CommandError> {
    use tauri::Manager;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let request = webview.resources_table().add(LinkingPreparation(tx));
    // Do not hold an admission or resource lock while the renderer calls
    // back into the host. A stalled or closed renderer cannot issue a code.
    let ready = channel.send(request).is_ok()
        && matches!(
            tokio::time::timeout(mesh_talk_core::node::Node::INVITATION_LIFETIME, rx).await,
            Ok(Ok(true))
        );
    if ready {
        return Ok(());
    }
    let _ = webview
        .resources_table()
        .take::<LinkingPreparation>(request);
    Err(CommandError::Authorization(
        "pairing preparation did not complete".into(),
    ))
}

#[tauri::command]
pub async fn start_linking<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    webview: tauri::Webview<R>,
    on_invitation_end: Option<tauri::ipc::JavaScriptChannelId>,
    on_prepare: Option<tauri::ipc::JavaScriptChannelId>,
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    password: Option<String>,
    sync_all: Option<bool>,
) -> Result<String, CommandError> {
    let channel = on_invitation_end.map(|id| id.channel_on(webview.clone()));
    let preparation = on_prepare.map(|id| id.channel_on(webview.clone()));
    let admission = RuntimeAdmission::capture_current(&app, &state)?
        .verify_identity(password, "link a Mesh-Talk device")
        .await?;
    if let Some(preparation) = preparation {
        admission.with_runtime(|_| Ok(())).await?;
        await_linking_preparation(&webview, preparation).await?;
    }
    prepare_linking_sync(&admission, sync_all).await?;
    let source_app = app.inner().clone();
    admission
        .clone()
        .detached(move |rt, admission| {
            Box::pin(async move {
                crate::shared_account_login::initialize_source(&source_app, admission, rt)?;
                if rt.handle().account_profile(rt.account_id())?.is_none() {
                    rt.handle()
                        .set_profile_display_name(&rt.display_name())
                        .map_err(CommandError::from)?;
                }
                Ok(())
            })
        })
        .await?;
    crate::shared_account_login::apply_current(
        handle,
        crate::data_dir(),
        app.inner().clone(),
        state.inner().clone(),
        admission.clone(),
    )
    .await?;
    admission
        .with_runtime(|rt| {
            let (code, receipt) = rt.handle().issue_computer_invitation();
            forward_invitation_end(receipt, channel);
            Ok(code)
        })
        .await
}

#[tauri::command]
pub async fn stop_linking(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
) -> Result<bool, CommandError> {
    RuntimeAdmission::capture_current(&app, &state)?
        .with_runtime(|rt| Ok(rt.handle().withdraw_invitation()))
        .await
}

#[tauri::command]
pub async fn link_device(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    peer: String,
    code: String,
    password: Option<String>,
    sync_all: Option<bool>,
) -> Result<String, CommandError> {
    let admission = RuntimeAdmission::capture_current(&app, &state)?
        .verify_identity(password, "link a Mesh-Talk device")
        .await?;
    prepare_linking_sync(&admission, sync_all).await?;
    let app = app.inner().clone();
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let rt = runtime;
                rt.link_device_with_account_access_checked_if(
                    &peer,
                    &code,
                    |snapshot| {
                        crate::shared_account_login::preflight(
                            &crate::data_dir(),
                            &app,
                            admission,
                            runtime,
                            snapshot,
                        )
                    },
                    |commit| admission.authorize_accept(runtime, commit),
                )
                .await
                .map_err(CommandError::from)
            })
        })
        .await
}

#[tauri::command]
pub async fn rekey_account(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
) -> Result<String, CommandError> {
    RuntimeAdmission::capture_current(&app, &state)?
        .with_runtime(move |rt| rt.rekey_account().map_err(CommandError::from))
        .await
}

/// An account (group of devices) as shown in the chat UI.
#[derive(Serialize)]
pub struct AccountInfo {
    pub account_id: String,
    pub device_count: usize,
    pub names: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact_expires_at_ms: Option<u64>,
}

#[tauri::command]
pub async fn list_accounts(
    app: tauri::State<'_, crate::state::AppState>,
    policy: tauri::State<'_, crate::contact_policy::HiddenContactsState>,
    state: tauri::State<'_, NodeState>,
) -> Result<Vec<AccountInfo>, CommandError> {
    let admission = RuntimeAdmission::capture_current(&app, &state)?;
    let lease = admission.lease().clone();
    let owner = lease.owner().to_owned();
    let node = state.inner().clone();
    #[cfg(test)]
    let captured = app.owner_command_captured.clone();
    let app = app.inner().clone();
    let policy = policy.inner().clone();
    tokio::task::spawn_blocking(move || {
        // Runtime first, matching startup and runtime admission. Never wait for
        // it while holding the session needed by an installation or producer.
        #[cfg(test)]
        if let Some(entered) = captured.lock().unwrap().as_ref() {
            let _ = entered.send("contact-runtime-wait");
        }
        let guard = node.0.blocking_read();
        policy.transaction_for_lease(&app, &lease, || {
            node.check_installation(&lease)
                .map_err(|error| error.to_string())?;
            // Capture fresh presence inside the policy transaction so an older
            // poll cannot undo a later contact deletion.
            let rt = guard.as_ref().ok_or("Node not started")?;
            if rt.host_account_id() != Some(owner.as_str()) {
                return Err("Contact roster requires this account's running node".into());
            }
            let mut peers = rt
                .handle()
                .cached_peer_snapshot()
                .map_err(|error| error.to_string())?;
            peers.sort_by_key(|peer| std::cmp::Reverse(peer.last_seen));
            let observed_at = std::time::Instant::now();
            let online = peers
                .iter()
                .filter(|peer| super::presence::peer_is_online(peer, observed_at))
                .filter_map(|peer| peer.account_id.clone())
                .collect();
            let live = peers
                .into_iter()
                .filter_map(|p| p.account_id.map(|id| (id, p.name, p.post_office)))
                .collect();
            let known = rt.known_account_ids().map_err(|e| e.to_string())?;
            // These are durable sent/received/file routes or restored legacy
            // recovery records, never authenticated transport/session routes.
            let legacy_history: std::collections::HashSet<_> = known.iter().cloned().collect();
            let mut rows = merge_account_rows(live, known);
            let known_names = rt
                .known_account_names()
                .map_err(|error| error.to_string())?;
            let personal = policy.personal_snapshot(&owner, &rt.handle())?;
            let deleted: std::collections::HashSet<_> = personal.deleted.iter().cloned().collect();
            rows.retain(|row| !deleted.contains(&row.account_id));
            match rt.handle().additional_contact_history_account_ids(
                rows.iter().map(|row| row.account_id.as_str()),
                &legacy_history,
                &deleted,
            ) {
                Ok(mut ever_history) => {
                    // Positive legacy history can arrive via custody while its
                    // verified sender is absent from the live roster. Discovery
                    // alone still cannot manufacture a historical contact.
                    let existing: std::collections::HashSet<_> =
                        rows.iter().map(|row| row.account_id.clone()).collect();
                    for account in &ever_history {
                        if !existing.contains(account) && !deleted.contains(account) {
                            rows.push(AccountInfo {
                                account_id: account.clone(),
                                device_count: 0,
                                names: Vec::new(),
                                contact_expires_at_ms: None,
                            });
                        }
                    }
                    rows.sort_by(|left, right| left.account_id.cmp(&right.account_id));
                    ever_history.extend(legacy_history);
                    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                        Ok(now) => {
                            let now_ms = now.as_millis().min(u64::MAX as u128) as u64;
                            if let Err(error) = policy.expire_empty_accounts(
                                &owner,
                                rt.account_id(),
                                &mut rows,
                                now_ms,
                                crate::contact_policy::ContactExpiryInputs {
                                    ever_history: &ever_history,
                                    online: &online,
                                    deleted: &deleted,
                                    history_for_absent: &|accounts| {
                                        rt.handle()
                                            .accounts_with_ever_history(accounts)
                                            .map_err(|error| error.to_string())
                                    },
                                },
                            ) {
                                log::warn!("Contact expiry unavailable: {error}");
                            }
                        }
                        Err(error) => log::warn!("Contact expiry clock unavailable: {error}"),
                    }
                }
                Err(error) => log::warn!("Contact history eligibility unavailable: {error}"),
            }
            fill_account_names(&mut rows, known_names);
            Ok(rows)
        })
    })
    .await
    .map_err(|_| CommandError::Internal("Contact policy task failed".into()))?
    .map_err(CommandError::from)
}

#[cfg(test)]
pub(crate) fn online_account_ids(
    peers: Vec<mesh_talk_core::discovery::roster::PeerRecord>,
) -> Vec<String> {
    let now = std::time::Instant::now();
    peers
        .into_iter()
        .filter(|p| !p.post_office && !p.presence_evidence(now).is_empty())
        .filter_map(|p| p.account_id)
        .collect()
}

fn merge_account_rows(live: Vec<(String, String, bool)>, known: Vec<String>) -> Vec<AccountInfo> {
    use std::collections::BTreeMap;
    let mut by_account: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for account_id in known {
        // A durable conversation remains a contact even if its only device currently
        // discovered is a relay. Live relay discovery alone never creates a row.
        by_account.entry(account_id).or_default();
    }
    for (account_id, name, post_office) in live {
        if !post_office {
            by_account.entry(account_id).or_default().push(name);
        }
    }
    by_account
        .into_iter()
        .map(|(account_id, names)| AccountInfo {
            contact_expires_at_ms: None,
            device_count: names.len(),
            names,
            account_id,
        })
        .collect()
}

fn fill_account_names(
    rows: &mut [AccountInfo],
    known: std::collections::HashMap<String, Vec<String>>,
) {
    for row in rows {
        if let Some(names) = known.get(&row.account_id).filter(|names| !names.is_empty()) {
            row.names = names.clone();
        }
    }
}

#[cfg(test)]
mod recovery_accounts_tests {
    use super::{fill_account_names, merge_account_rows};

    #[test]
    fn deletion_presence_uses_the_same_source_evidence_as_ui() {
        use mesh_talk_core::{
            discovery::roster::{PeerEndpoint, PeerRecord, RouteSource},
            identity::device::DeviceIdentity,
        };
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let fresh = PeerRecord {
            public: DeviceIdentity::generate().public(),
            addr: "127.0.0.1:1234".parse().unwrap(),
            routes: vec![PeerEndpoint {
                addr: "127.0.0.1:1234".parse().unwrap(),
                source: RouteSource::Lan,
                last_seen: now,
                last_authenticated: None,
                routed_rtt: None,
                presence_expires_at: None,
                presence_origin_expires_at: None,
                registration_origin: None,
                origin_hops: None,
            }],
            name: "Alice".into(),
            post_office: false,
            account_id: Some("alice".into()),
            last_seen: now,
        };
        let mut stale = fresh.clone();
        stale.routes[0].last_seen -= Duration::from_secs(31);
        assert!(super::online_account_ids(vec![stale.clone()]).is_empty());
        assert_eq!(
            super::online_account_ids(vec![stale, fresh.clone()]),
            vec!["alice"]
        );

        let mut routed = fresh.clone();
        routed.last_seen -= Duration::from_secs(10);
        routed.routes[0].last_seen -= Duration::from_secs(10);
        routed.routes[0].source = RouteSource::RoutedQuery;
        assert_eq!(super::online_account_ids(vec![routed]), vec!["alice"]);

        for source in [RouteSource::Gateway, RouteSource::PostOffice] {
            let mut indirect = fresh.clone();
            indirect.routes[0].source = source;
            indirect.routes[0].presence_expires_at = Some(now - Duration::from_secs(1));
            assert!(super::online_account_ids(vec![indirect]).is_empty());
        }
        let mut relay = fresh.clone();
        relay.post_office = true;
        assert!(super::online_account_ids(vec![relay]).is_empty());
        let mut route_only = fresh;
        route_only.routes.clear();
        assert!(super::online_account_ids(vec![route_only]).is_empty());
    }

    #[test]
    fn offline_account_keeps_known_name_without_live_devices() {
        let mut rows = merge_account_rows(vec![], vec!["abcd".into()]);
        fill_account_names(
            &mut rows,
            std::collections::HashMap::from([("abcd".into(), vec!["Messi10".into()])]),
        );
        assert_eq!(rows[0].names, vec!["Messi10"]);
        assert_eq!(rows[0].device_count, 0);

        let mut live = merge_account_rows(vec![("abcd".into(), "New name".into(), false)], vec![]);
        fill_account_names(
            &mut live,
            std::collections::HashMap::from([("abcd".into(), vec!["New name".into()])]),
        );
        assert_eq!(live[0].names, vec!["New name"]);
        assert_eq!(live[0].device_count, 1);
    }

    #[test]
    fn offline_history_account_is_listed_with_zero_live_devices() {
        let rows = merge_account_rows(vec![], vec!["abcd".into()]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].account_id, "abcd");
        assert_eq!(rows[0].device_count, 0);
        assert!(rows[0].names.is_empty());
    }

    #[test]
    fn live_and_history_accounts_are_not_duplicated() {
        let rows = merge_account_rows(
            vec![("abcd".into(), "Alice".into(), false)],
            vec!["abcd".into()],
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].device_count, 1);
        assert_eq!(rows[0].names, vec!["Alice"]);
    }

    #[test]
    fn discovered_post_office_is_not_listed_as_a_dm_account() {
        let rows = merge_account_rows(
            vec![
                ("relay-account".into(), "mac2015-post-office".into(), true),
                ("friend-account".into(), "Alice".into(), false),
            ],
            vec![],
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].account_id, "friend-account");
        assert_eq!(rows[0].names, vec!["Alice"]);
    }

    #[test]
    fn normal_device_sharing_a_relay_account_remains_a_dm_contact() {
        let rows = merge_account_rows(
            vec![
                ("shared-account".into(), "Relay".into(), true),
                ("shared-account".into(), "Alice".into(), false),
            ],
            vec!["shared-account".into()],
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].account_id, "shared-account");
        assert_eq!(rows[0].device_count, 1);
        assert_eq!(rows[0].names, vec!["Alice"]);
    }

    #[test]
    fn history_contact_remains_when_only_its_relay_device_is_online() {
        let rows = merge_account_rows(
            vec![("shared-account".into(), "Relay".into(), true)],
            vec!["shared-account".into()],
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].account_id, "shared-account");
        assert_eq!(rows[0].device_count, 0);
        assert!(rows[0].names.is_empty());
    }
}

#[cfg(test)]
#[test]
fn invitation_preparation_is_scoped_single_use_and_fails_closed() {
    let mut owner = tauri::ResourceTable::default();
    let mut unrelated = tauri::ResourceTable::default();
    for ready in [false, true] {
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let id = owner.add(LinkingPreparation(tx));
        assert!(!consume_preparation(&mut unrelated, id, true));
        assert!(consume_preparation(&mut owner, id, ready));
        assert!(!consume_preparation(&mut owner, id, true));
        assert_eq!(rx.try_recv(), Ok(ready));
        assert!(!owner.has(id));
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let id = owner.add(LinkingPreparation(tx));
    drop(rx);
    assert!(!consume_preparation(&mut owner, id, true));
    assert!(!owner.has(id));
}

#[cfg(test)]
#[tokio::test]
async fn invitation_channel_distinguishes_authorization_from_invalidation() {
    for consumed in [false, true] {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (out, mut messages) = tokio::sync::mpsc::unbounded_channel();
        forward_invitation_end(
            rx,
            Some(tauri::ipc::Channel::new(move |payload| {
                let tauri::ipc::InvokeResponseBody::Json(json) = payload else {
                    panic!("unexpected pairing payload")
                };
                out.send(json).unwrap();
                Ok(())
            })),
        );
        if consumed {
            tx.send(()).unwrap();
        } else {
            drop(tx);
        }
        assert_eq!(messages.recv().await.unwrap(), consumed.to_string());
        assert!(messages.recv().await.is_none());
    }
}

#[cfg(test)]
mod peer_query_tests {
    use super::*;
    use mesh_talk_core::node::NodeRuntime;
    use std::time::Duration;
    use tauri::Manager;

    async fn start(root: &std::path::Path, owner: &str) -> NodeRuntime {
        NodeRuntime::start(
            root,
            owner,
            owner,
            "test-password",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn list_peers_preserves_cache_failure_and_recovers() {
        use mesh_talk_core::{
            discovery::{Announce, announce::encode},
            identity::{account::Account, device::DeviceIdentity},
        };
        let root = tempfile::tempdir().unwrap();
        let target = start(root.path(), "target").await;
        let target_port = target.discovery_port();
        let state = NodeState::default();
        *state.0.write().await = Some(target);
        let app = tauri::test::mock_builder()
            .manage(state.clone())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let sender = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let warm_identity = DeviceIdentity::generate();
        let warm_account = Account::generate();
        let warm = Announce::new_with_account(&warm_identity, &warm_account, "warm", 9);
        sender
            .send_to(&encode(&warm), ("127.0.0.1", target_port))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if list_peers(app.state())
                    .await
                    .unwrap()
                    .iter()
                    .any(|peer| peer.user_id == warm_identity.user_id())
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let cache = root.path().join("accounts/target/peer-proofs");
        let bytes = std::fs::read(&cache).unwrap();
        std::fs::remove_file(&cache).unwrap();
        std::fs::create_dir(&cache).unwrap();
        // An unchanged cached proof owns no disk write. Only a new certified
        // identity after this fault can qualify persistence-error propagation.
        assert!(list_peers(app.state()).await.is_ok());
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&identity, &account, "fresh", 9);
        sender
            .send_to(&encode(&proof), ("127.0.0.1", target_port))
            .await
            .unwrap();
        let failed = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let result = list_peers(app.state()).await;
                if result.is_err() {
                    break result;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;

        std::fs::remove_dir(&cache).unwrap();
        std::fs::write(&cache, bytes).unwrap();
        let recovered = list_peers(app.state()).await;
        state.0.write().await.take().unwrap().stop().await;
        assert!(
            matches!(failed, Ok(Err(CommandError::Io(_)))),
            "a new certified proof must preserve its persistence IO failure"
        );
        assert!(
            recovered
                .unwrap()
                .iter()
                .any(|peer| peer.user_id == identity.user_id()
                    && peer.account_id.as_deref() == Some(account.account_id().as_str())),
            "restored storage must expose the exact newly certified identity"
        );
    }

    // These controls hold the injected observer future, not physical Core IO.
    // The real managed-handler test above qualifies filesystem error composition.
    async fn held_snapshot_control(replacement: Option<bool>) {
        let root = tempfile::tempdir().unwrap();
        let replacement_root = tempfile::tempdir().unwrap();
        let state = NodeState::default();
        *state.0.write().await = Some(start(root.path(), "owner").await);
        let replacement_runtime = if replacement == Some(true) {
            Some(start(replacement_root.path(), "owner").await)
        } else {
            None
        };
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let task_state = state.clone();
        let query = tokio::spawn(async move {
            list_peers_with_snapshot(&task_state, |node| async move {
                entered_tx.send(()).unwrap();
                release_rx.await.unwrap();
                node.cached_peer_snapshot_async().await
            })
            .await
        });
        entered_rx.await.unwrap();
        let access = tokio::time::timeout(Duration::from_secs(2), state.0.write()).await;
        let progressed = access.is_ok();
        let mut retired = None;
        if let Ok(mut guard) = access
            && replacement.is_some()
        {
            retired = guard.take();
            *guard = replacement_runtime;
        }
        release_tx.send(()).unwrap();
        let result = query.await.unwrap();
        if let Some(runtime) = retired {
            runtime.stop().await;
        }
        if let Some(runtime) = state.0.write().await.take() {
            runtime.stop().await;
        }
        assert!(
            progressed,
            "runtime installation must progress while snapshot is held"
        );
        if replacement.is_some() {
            assert!(
                result.is_err(),
                "an obsolete runtime cannot publish its snapshot"
            );
        } else {
            assert!(
                result.is_ok(),
                "the same runtime may publish after the hold"
            );
        }
    }

    #[tokio::test]
    async fn held_peer_snapshot_releases_runtime_slot() {
        held_snapshot_control(None).await;
    }

    #[tokio::test]
    async fn held_peer_snapshot_rejects_same_owner_runtime_replacement() {
        held_snapshot_control(Some(true)).await;
    }

    #[tokio::test]
    async fn held_peer_snapshot_rejects_removed_runtime() {
        held_snapshot_control(Some(false)).await;
    }
}
