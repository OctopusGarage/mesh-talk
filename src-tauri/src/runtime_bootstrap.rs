//! Starts the account-scoped node runtime and publishes its inbound events.
//! Session authority and runtime installation stay together at this boundary.

mod device_info;
pub(crate) mod phone_tls;
mod publication;

use crate::chat_commands::RuntimeAuthority;
use tauri::{Emitter, Manager};

// ---------------------------------------------------------------------------
// Node lifecycle bridge
// ---------------------------------------------------------------------------

/// Startup errors can embed the account directory. Redact every occurrence at
/// the logging boundary while preserving the error category and remaining context.
pub(crate) fn node_start_error_for_log(
    error: &mesh_talk_core::node::RuntimeError,
    account_id: &str,
) -> String {
    let diagnostic = error.to_string();
    if account_id.is_empty() {
        diagnostic
    } else {
        diagnostic.replace(account_id, "[account]")
    }
}

fn select_desktop_discovery_port(
    fallback: u16,
    configured: Option<std::num::NonZeroU16>,
) -> (u16, Option<tokio::net::UdpSocket>) {
    let Some(port) = configured
        .map(std::num::NonZeroU16::get)
        .filter(|port| *port != fallback)
    else {
        return (fallback, None);
    };
    match mesh_talk_core::transport::net::discovery_socket(port) {
        Ok(socket) => (port, Some(socket)),
        Err(error) => {
            log::warn!(
                "Cannot bind configured UDP discovery port {port}: {error}; using {fallback}"
            );
            (fallback, None)
        }
    }
}

// A packaged acceptance build uses the normal optimized desktop and lock
// authorization. An inherited build flag must never opt a published tag in.
fn forum_acceptance_build(version: &str, opt_in: Option<&str>) -> bool {
    version.ends_with("-dev") && opt_in == Some("1")
}

/// Spawn the node runtime in the background, wiring its inbound callbacks to the
/// app's Tauri events, and store it in `node_handle`. Shared by login and by account
/// adoption after device linking (which drops the old runtime and re-spawns; `start`
/// reloads the account keystore, so a re-spawn adopts a freshly-linked account secret).
/// `account_id` is the host-app namespace for the data directory — distinct from the
/// node's cryptographic account.
pub(crate) fn spawn_node_runtime<R: tauri::Runtime>(
    app_handle: tauri::AppHandle<R>,
    lease: crate::state::SessionLease,
    password: String,
    node_handle: crate::chat_commands::NodeState,
    session: crate::state::SessionState,
) -> Option<RuntimeAuthority> {
    let integration_lease = lease.clone();
    let integration_state = app_handle.state::<crate::state::AppState>().inner().clone();
    let authority = RuntimeAuthority::request(session, lease, node_handle.clone()).ok()?;
    let requested = authority.clone();
    let observation = authority.observation_lifetime();
    tauri::async_runtime::spawn(async move {
        let _observation = observation;
        let Ok(mut permit) = authority.begin().await else {
            return;
        };
        let display_name = permit.display_name.clone();
        let account_id = authority.lease.owner().to_owned();
        // The base directory for node per-account data (the app's `~/.mesh-talk`).
        #[cfg(test)]
        let (base_dir, discovery_port) = node_handle
            .4
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| (crate::data_dir(), crate::configured_discovery_port()));
        #[cfg(not(test))]
        let (base_dir, discovery_port) = (crate::data_dir(), crate::configured_discovery_port());
        let relay_settings = app_handle
            .state::<crate::settings::SettingsState>()
            .get_for_owner(&account_id)
            .unwrap_or_else(|_| crate::settings::AppSettings {
                post_office_enabled: false,
                assistance: mesh_talk_core::node::NetworkAssistance {
                    enabled: false,
                    ..Default::default()
                },
                ..Default::default()
            });
        // A replacement releases the retired context before reacquiring. A
        // retained external SDK handle keeps the profile busy by design.
        drop(permit.take_retired());
        // Test/evaluation entry points retain their explicit discovery endpoint.
        let (discovery_port, discovery_socket) =
            if discovery_port == mesh_talk_core::node::DEFAULT_DISCOVERY_PORT {
                select_desktop_discovery_port(discovery_port, relay_settings.discovery_port)
            } else {
                (discovery_port, None)
            };
        let startup =
            mesh_talk_core::node::RuntimeStartup::bounded(mesh_talk_core::node::RuntimeConfig {
                base_dir: &base_dir,
                account_id: &account_id,
                display_name: &display_name,
                password: &password,
                discovery_port,
                post_office_enabled: relay_settings.post_office_enabled,
                #[cfg(not(test))]
                candidate_source: Some(crate::routed_discovery::desktop_candidates(discovery_port)),
                #[cfg(test)]
                candidate_source: None,
            })
            .with_network(mesh_talk_core::node::RuntimeNetworkOptions {
                post_office_send_enabled: relay_settings.post_office_send_enabled,
                post_office_receive_enabled: relay_settings.post_office_receive_enabled,
                physical_lan_only: relay_settings.physical_lan_only,
            })
            .with_assistance(relay_settings.assistance)
            .with_optional_features(relay_settings.optional_features.policy())
            .with_peer_mailbox(relay_settings.peer_mailbox.clone())
            .with_network_cost(mesh_talk_core::node::NetworkCost::Unknown);
        let startup = match discovery_socket {
            Some(socket) => startup.with_discovery_socket(socket),
            None => startup,
        };
        permit.track_startup(startup.completion());
        match mesh_talk_core::node::NodeRuntime::start_owned(
            startup,
            |identity| {
                authority.observe_identity(identity).map_err(|_| {
                    mesh_talk_core::node::RuntimeError::Io(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "startup superseded",
                    ))
                })
            },
            |launch| {
                authority
                    .current(|info| launch(&info.user.display_name))
                    .map_err(|_| {
                        mesh_talk_core::node::RuntimeError::Io(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "session replaced",
                        ))
                    })
                    .and_then(std::convert::identity)
            },
        )
        .await
        {
            Ok(runtime) => {
                let direct_app = app_handle.clone();
                runtime
                    .handle()
                    .enable_direct_files(std::sync::Arc::new(move || {
                        let _ = direct_app.emit("direct-file-changed", ());
                    }));
                let session = integration_state.session().clone();
                let generation = authority.lease.generation();
                let lock = integration_state.app_lock().clone();
                let discussions = if cfg!(any(debug_assertions, test))
                    || forum_acceptance_build(
                        crate::updates::current_build_version(),
                        option_env!("MESH_TALK_FORUM_ACCEPTANCE"),
                    ) {
                    lock.subscribe_authorization().ok()
                } else {
                    None
                };
                runtime.handle().set_discussion_authorization(discussions);
                runtime.handle().set_direct_host_guard(move || {
                    session.generation() == generation && !lock.is_locked()
                });
                relay_settings.install_local_policy(&runtime.handle());
                // The conservative default remains effective if startup loses
                // its session, settings revision, or unlocked authority.
                let _ = crate::settings::prepare_origin_for_publication(
                    &runtime.handle(),
                    &authority,
                    &integration_state,
                    &app_handle.state::<crate::settings::SettingsState>(),
                )
                .await;
                let publisher = authority.clone();
                let node = runtime.handle();
                let _ = tokio::task::spawn_blocking(move || {
                    let info = device_info::current();
                    let _ = publisher.current(|_| {
                        if node
                            .set_device_hostname(Some(node.device_label().display()))
                            .is_err()
                        {
                            log::warn!("Private device hostname publication failed");
                        }
                        let _ = node.publish_desktop_info(info);
                    });
                })
                .await;
                // Upgrade an original, still-unlinked desktop profile once. A
                // joining device already has both certified devices and must
                // never seed its previous local nickname into the kept account.
                let _ = authority.current(|info| {
                    if let Err(error) = bind_account_profile(
                        &base_dir,
                        &account_id,
                        &runtime,
                        &info.user.display_name,
                    ) {
                        log::warn!("Account profile binding failed: {error}");
                    }
                });
                if !publication::install(
                    &app_handle,
                    &authority,
                    permit,
                    runtime,
                    &base_dir,
                    &integration_state,
                    &node_handle,
                )
                .await
                {
                    return;
                }
                // Keep startup's exact session and installation authority through
                // trust publication and every relay-policy commit after a wait.
                let Ok(admission) = crate::runtime_admission::RuntimeAdmission::capture_lease(
                    &integration_state,
                    &node_handle,
                    &integration_lease,
                ) else {
                    return;
                };
                let trust = admission
                    .with_runtime(|runtime| {
                        if let Some(path) =
                            crate::config_store::account_path(&base_dir, &account_id, "trust.json")
                        {
                            crate::trust::install_grants_at(
                                &app_handle.state::<crate::trust::TrustState>(),
                                &runtime.handle(),
                                &path,
                            )?;
                        }
                        Ok(())
                    })
                    .await;
                match trust {
                    Ok(()) => {}
                    Err(crate::commands::CommandError::Io(_)) => {
                        log::warn!("Stored trust unavailable during startup")
                    }
                    Err(_) => return,
                }
                if let Err(error) = crate::settings::apply_startup_settings(
                    admission,
                    app_handle
                        .state::<crate::settings::SettingsState>()
                        .inner()
                        .clone(),
                )
                .await
                {
                    log::warn!("Startup relay settings were not applied: {error}");
                }
                if let Err(error) = crate::integrations::local_access::restore(
                    &integration_state,
                    &node_handle,
                    &integration_lease,
                    &base_dir,
                    std::sync::Arc::new({
                        let handle = app_handle.clone();
                        move |event| {
                            let _ = handle.emit("integration-message-accepted", event);
                        }
                    }),
                )
                .await
                {
                    log::warn!("Desktop integration settings were not applied: {error}");
                }
                // Keep lifecycle diagnostics without persisting an account identifier.
                log::info!("Node started");
            }
            Err(e) => log::warn!(
                "Node failed to start: {}",
                node_start_error_for_log(&e, &account_id)
            ),
        }
    });
    Some(requested)
}

/// A local migration marker records which cryptographic account has already
/// reconciled its legacy desktop nickname. New records also distinguish an
/// adopted account awaiting its source profile from the old string-only marker.
fn bind_account_profile(
    base: &std::path::Path,
    owner: &str,
    runtime: &mesh_talk_core::node::NodeRuntime,
    local_name: &str,
) -> Result<(), crate::commands::CommandError> {
    let path = crate::config_store::account_path(base, owner, "profile-binding.json")
        .ok_or_else(|| crate::commands::CommandError::Validation("invalid profile owner".into()))?;
    let marker = crate::config_store::read_optional_json::<serde_json::Value>(&path, u64::MAX)?;
    let invalid = || crate::commands::CommandError::Io("Invalid profile binding marker".into());
    let (previous, legacy) = match &marker {
        None => (None, false),
        Some(serde_json::Value::String(account)) => (Some(account.as_str()), true),
        Some(serde_json::Value::Object(record))
            if record.get("version").is_none_or(|v| v.as_u64() == Some(1)) =>
        {
            (
                Some(
                    record
                        .get("account_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(invalid)?,
                ),
                false,
            )
        }
        Some(_) => return Err(invalid()),
    };
    if previous.is_some_and(|id| id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit())) {
        return Err(invalid());
    }
    let same_account = previous == Some(runtime.account_id());
    if !legacy && same_account {
        return Ok(());
    }
    // The old marker could mark an already-bound legacy account complete even
    // though no shared profile existed. Recover its established local name once.
    // A fresh adoption never takes this branch: record the new object marker
    // even while its source profile is pending, so restart cannot publish the
    // joining device's unrelated old name ahead of the delayed source card.
    let recover_bound_legacy = legacy
        && same_account
        && runtime
            .handle()
            .account_profile(runtime.account_id())?
            .is_none();
    if recover_bound_legacy || (!same_account && runtime.handle().linked_devices().len() == 1) {
        runtime.handle().set_profile_display_name(local_name)?;
        runtime.set_display_name(local_name);
    }
    crate::config_store::write_account(
        &path,
        &serde_json::json!({ "version": 1, "account_id": runtime.account_id() }),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProfileCheck {
    Verify,
    Repair,
}

async fn wait_for_profile_check(
    changes: &mut tokio::sync::watch::Receiver<()>,
    stopping: &mut tokio::sync::oneshot::Receiver<()>,
    deadline: (tokio::time::Instant, ProfileCheck),
) -> Option<ProfileCheck> {
    tokio::select! {
        biased;
        _ = stopping => None,
        // changed() marks the selected revision seen. A timer must never
        // mark a later commit seen on behalf of a header-only repair.
        changed = changes.changed() => changed.ok().map(|()| ProfileCheck::Verify),
        _ = tokio::time::sleep_until(deadline.0) => Some(deadline.1),
    }
}

/// The authenticated account profile is authoritative across device linking and restarts.
/// Only nickname needs projection into host credentials; bio/avatar remain core-owned.
async fn reconcile_account_profile<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    authority: RuntimeAuthority,
    state: crate::state::AppState,
    node: crate::chat_commands::NodeState,
    mut changes: tokio::sync::watch::Receiver<()>,
    mut stopping: tokio::sync::oneshot::Receiver<()>,
) {
    use tokio::time::{Duration, Instant};

    const REPAIR: Duration = Duration::from_secs(300);
    const RETRY: Duration = Duration::from_millis(500);
    let mut deadline = (Instant::now(), ProfileCheck::Verify);
    while let Some(check) = wait_for_profile_check(&mut changes, &mut stopping, deadline).await {
        deadline = (Instant::now() + REPAIR, ProfileCheck::Repair);
        let auth = tokio::select! {
            _ = &mut stopping => return,
            auth = state.auth_operation.clone().lock_owned() => auth,
        };
        let guard = tokio::select! { _ = &mut stopping => return, guard = node.0.read() => guard };
        let Some(runtime) = guard.as_ref() else {
            return;
        };
        // On a repair only, a matching header is sufficient to do nothing.
        // A drift in either projection requires the verified signed card.
        let projected = if check == ProfileCheck::Repair {
            let name = runtime.display_name();
            let Ok(aligned) = authority.current(|info| info.user.display_name == name) else {
                return;
            };
            aligned.then_some(name)
        } else {
            None
        };
        let name = match runtime
            .handle()
            .own_profile_name_for_projection(projected.as_deref())
        {
            Ok(Some(name)) => name,
            Ok(None) => continue,
            Err(error) => {
                log::warn!(
                    "Account profile reconciliation deferred after storage failure: {error}"
                );
                deadline = (Instant::now() + RETRY, ProfileCheck::Verify);
                continue;
            }
        };
        if mesh_talk_core::identity::user::User::validate_display_name(&name).as_ref()
            != Some(&name)
        {
            continue;
        }
        let Ok(needs_update) = authority.current(|info| {
            if runtime.display_name() != name {
                runtime.set_display_name(&name);
            }
            info.user.display_name != name
        }) else {
            return;
        };
        let identity = (
            runtime.account_id().to_owned(),
            runtime.user_id().to_owned(),
        );
        drop(guard);
        if !needs_update {
            continue;
        }
        let service = state.auth_service().clone();
        let lease = authority.lease.clone();
        let Ok(password) = authority.current(|info| info.password.clone()) else {
            return;
        };
        let updated = tokio::task::spawn_blocking(move || {
            let _auth = auth;
            service.rename_session(&lease, &password, &name)
        })
        .await;
        if let Ok(Ok(user)) = updated {
            let _ = authority.current(|_| {
                if crate::reception_host::invalidate_identity(&app,authority.lease.owner(),&identity.0,&identity.1) {return;}
                let _ = app.emit(
                    "account-profile-changed",
                    serde_json::json!({"user": crate::commands::UserInfo::from(user), "account_id": identity.0, "device_id": identity.1}),
                );
            });
        } else {
            deadline = (Instant::now() + RETRY, ProfileCheck::Verify);
        }
    }
}

/// A runtime-owned producer: exact startup authority protects each synchronous
/// emit, and retirement cancels/joins the task with the other host producers.
async fn forward_channel_changes<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    authority: RuntimeAuthority,
    account_id: String,
    device_id: String,
    mut changes: tokio::sync::broadcast::Receiver<mesh_talk_core::eventlog::event::ConversationId>,
) {
    loop {
        let channel_id = match changes.recv().await {
            Ok(id) => Some(hex::encode(id.as_bytes())),
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        };
        if authority
            .current(|_| {
                crate::events::emit_channel_changed(
                    &app,
                    crate::events::ChannelChangedEvent {
                        owner: authority.lease.owner().to_owned(),
                        account_id: account_id.clone(),
                        device_id: device_id.clone(),
                        channel_id,
                    },
                );
            })
            .is_err()
        {
            return;
        }
    }
}

async fn after_install(
    mut ready: tokio::sync::watch::Receiver<bool>,
    operation: impl std::future::Future<Output = ()>,
) {
    if ready.wait_for(|installed| *installed).await.is_err() {
        return;
    }
    operation.await;
}

async fn forward_ui_changes<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    authority: RuntimeAuthority,
    account: String,
    device: String,
    reception_scope: Option<crate::reception_host::Scope>,
    mut observed: mesh_talk_core::node::DesktopUiRevisions,
    mut changes: tokio::sync::watch::Receiver<mesh_talk_core::node::DesktopUiRevisions>,
) {
    while changes.changed().await.is_ok() {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let current = *changes.borrow_and_update();
        let documents = current.documents != observed.documents;
        let status = current.sync_status != observed.sync_status;
        let receipts = current.read_receipts != observed.read_receipts;
        let received = current.reception != observed.reception;
        let delivery = if current.delivery != observed.delivery {
            Some("delivery")
        } else {
            (current.private_delivery != observed.private_delivery).then_some("private_delivery")
        };
        let kinds = if current.state != observed.state || (received && reception_scope.is_none()) {
            [Some("state"), None, None, None]
        } else {
            [
                documents.then_some("documents"),
                status.then_some("sync_status"),
                (receipts && !documents).then_some("read_receipts"),
                delivery,
            ]
        };
        // A later revision during emission remains ready on the next changed().
        // Broad state covers both narrow domains in this captured batch only.
        observed = current;
        let has_state_change = kinds.iter().any(Option::is_some);
        for kind in kinds.into_iter().flatten() {
            if authority
                .current(|_| {
                    crate::events::emit_node_state_changed(
                        &app,
                        crate::events::NodeStateChangedEvent {
                            owner: authority.lease.owner().to_owned(),
                            account_id: account.clone(),
                            device_id: device.clone(),
                            kind,
                        },
                    );
                })
                .is_err()
            {
                return;
            }
        }
        if received
            && !has_state_change
            && let Some(scope) = reception_scope.as_ref()
            && authority
                .current(|_| crate::reception_host::wake(&app, scope))
                .is_err()
        {
            return;
        }
    }
}

async fn forward_state_changes<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    authority: RuntimeAuthority,
    account: String,
    device: String,
    kind: &'static str,
    roster_scope: Option<crate::reception_host::Scope>,
    mut changes: tokio::sync::watch::Receiver<u64>,
) {
    use tokio::time::{Duration, Instant};
    let presentation = roster_scope
        .as_ref()
        .and_then(|_| app.try_state::<crate::window_visibility::MainPresentation>());
    let hidden = || presentation.as_ref().is_some_and(|state| !state.is_shown());
    let mut focus = presentation.as_ref().map(|state| state.focus.subscribe());
    let mut next_unfocused = Instant::now();
    let batch = Duration::from_millis(if kind == "roster" { 1000 } else { 100 });
    while changes.changed().await.is_ok() {
        // Activation reads the current roster. Hidden renewals have no
        // durable work and need neither a timer nor a WebView dispatch.
        if hidden() {
            if authority.current(|_| ()).is_err() {
                return;
            }
            continue;
        }
        let ordinary = Instant::now() + batch;
        // A renewal storm must not wake the WebView just to discard a hint.
        // Keep the first batch prompt, and never extend a pending deadline.
        // No watch borrow, runtime guard or window query spans the wait.
        if let Some(focus) = &mut focus
            && next_unfocused > ordinary
        {
            let _ = tokio::time::timeout_at(next_unfocused, focus.wait_for(|v| *v)).await;
        }
        if ordinary > Instant::now() {
            tokio::time::sleep_until(ordinary).await;
        }
        changes.borrow_and_update();
        if authority
            .current(|_| {
                if let Some(scope) = &roster_scope {
                    // Recheck after both waits and acquiring session authority.
                    if hidden() {
                        return;
                    }
                    next_unfocused = Instant::now() + Duration::from_secs(3);
                    // Renewals describe current presence. The next renewal or
                    // startup snapshot repairs a lost hint without a receipt.
                    if !crate::app_lock::app_locked(&app)
                        && let Err(error) = app.emit("node-roster-changed", scope)
                    {
                        log::warn!("Failed to emit roster invalidation: {error}");
                    }
                    return;
                }
                crate::events::emit_node_state_changed(
                    &app,
                    crate::events::NodeStateChangedEvent {
                        owner: authority.lease.owner().to_owned(),
                        account_id: account.clone(),
                        device_id: device.clone(),
                        kind,
                    },
                )
            })
            .is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_talk_core::eventlog::event::ConversationId;
    use tauri::Listener;

    #[test]
    fn packaged_forum_acceptance_requires_an_explicit_development_build() {
        let base = env!("CARGO_PKG_VERSION");
        let dev = format!("{base}-dev");
        assert!(forum_acceptance_build(&dev, Some("1")));
        for flag in [None, Some(""), Some("0"), Some("true")] {
            assert!(!forum_acceptance_build(&dev, flag));
        }
        for tag in [
            base.to_owned(),
            format!("{base}.1"),
            format!("{base}-nightly.1.1"),
        ] {
            assert!(!forum_acceptance_build(&tag, Some("1")));
        }
    }

    #[tokio::test]
    async fn discovery_port_override_owns_the_socket_and_falls_back_if_unavailable() {
        use std::num::NonZeroU16;
        let reserve = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        let port = reserve.local_addr().unwrap().port();
        let configured = NonZeroU16::new(port);
        let (selected, socket) = select_desktop_discovery_port(47474, configured);
        assert_eq!(selected, 47474);
        assert!(socket.is_none());
        drop(reserve);

        let (selected, socket) = select_desktop_discovery_port(47474, configured);
        assert_eq!(selected, port);
        assert_eq!(socket.unwrap().local_addr().unwrap().port(), port);
    }

    #[test]
    fn inbound_dispatch_does_not_acquire_session_until_main_thread_execution() {
        let (session, _, authority) = authority();
        let lease = authority.lease.clone();
        let published = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = published.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let worker = session
            .matching(&lease, |_| {
                let worker = std::thread::spawn(move || {
                    send.send(authority.queued_current(move || {
                        observed.store(true, std::sync::atomic::Ordering::SeqCst);
                    }))
                    .unwrap();
                });
                let queued = receive.recv_timeout(std::time::Duration::from_secs(2));
                (worker, queued)
            })
            .unwrap();
        worker.0.join().unwrap();
        assert!(!published.load(std::sync::atomic::Ordering::SeqCst));
        worker
            .1
            .expect("dispatch must not wait for the session lock")();
        assert!(published.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn queued_inbound_event_rechecks_session_and_runtime_before_publication() {
        for replace_runtime in [false, true] {
            let (session, node, authority) = authority();
            let published = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let observed = published.clone();
            let queued = authority.queued_current(move || {
                observed.store(true, std::sync::atomic::Ordering::SeqCst);
            });
            if replace_runtime {
                node.next_lifecycle_ticket();
            } else {
                session.clear();
            }
            queued();
            assert!(!published.load(std::sync::atomic::Ordering::SeqCst));
        }
    }

    fn authority() -> (
        crate::state::SessionState,
        crate::chat_commands::NodeState,
        RuntimeAuthority,
    ) {
        let session = crate::state::SessionState::default();
        let node = crate::chat_commands::NodeState::empty();
        let lease = session.publish(
            "token".into(),
            crate::services::user::User {
                user_id: "host-owner".into(),
                account_login_name: None,
                name: "owner".into(),
                display_name: "Owner".into(),
                address: "fixture".into(),
                created_at: 0,
                last_seen: 0,
                is_online: true,
            },
            "password".into(),
        );
        let authority = RuntimeAuthority::request(session.clone(), lease, node.clone()).unwrap();
        (session, node, authority)
    }

    fn startup_projection(
        session: &crate::state::SessionState,
        node: &crate::chat_commands::NodeState,
        authority: &RuntimeAuthority,
    ) -> serde_json::Value {
        serde_json::to_value(
            node.startup_identity(
                session,
                &authority.lease,
                &crate::app_lock::AppLock::default(),
            )
            .unwrap(),
        )
        .unwrap()
    }

    fn observed_identity(account: &str) -> mesh_talk_core::node::RuntimeIdentity {
        mesh_talk_core::node::RuntimeIdentity {
            account_id: account.into(),
            device_id: "device".into(),
        }
    }

    #[test]
    fn startup_identity_failure_and_cancellation_clear_only_current_observation() {
        let (session, node, authority) = authority();
        let lifetime = authority.observation_lifetime();
        let pending = startup_projection(&session, &node, &authority);
        assert_eq!(pending["phase"], "pending");
        assert!(pending.get("account_id").is_none());
        authority
            .observe_identity(observed_identity("first-account"))
            .unwrap();
        assert_eq!(
            startup_projection(&session, &node, &authority)["account_id"],
            "first-account"
        );
        drop(lifetime);
        let failed = startup_projection(&session, &node, &authority);
        assert_eq!(failed["phase"], "failed");
        assert!(failed.get("account_id").is_none());
        assert!(failed.get("device_id").is_none());

        let replacement =
            RuntimeAuthority::request(session.clone(), authority.lease.clone(), node.clone())
                .unwrap();
        let replacement_lifetime = replacement.observation_lifetime();
        assert_ne!(
            pending["startup_id"],
            startup_projection(&session, &node, &replacement)["startup_id"]
        );
        replacement
            .observe_identity(observed_identity("adopted-account"))
            .unwrap();
        assert!(
            authority
                .observe_identity(observed_identity("stale-account"))
                .is_err()
        );
        drop(authority.observation_lifetime());
        assert_eq!(
            startup_projection(&session, &node, &replacement)["account_id"],
            "adopted-account"
        );
        node.next_lifecycle_ticket();
        assert!(startup_projection(&session, &node, &replacement).is_null());
        drop(replacement_lifetime);
    }

    #[tokio::test]
    async fn startup_identity_cancelled_while_waiting_for_serialization_clears_pending() {
        let (session, node, authority) = authority();
        let gate = node.test_startup_gate().lock().await;
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let task_authority = authority.clone();
        let task = tokio::spawn(async move {
            let _observation = task_authority.observation_lifetime();
            entered_tx.send(()).unwrap();
            let _permit = task_authority.begin().await.unwrap();
        });
        entered_rx.await.unwrap();
        task.abort();
        assert!(task.await.is_err());
        assert_eq!(
            startup_projection(&session, &node, &authority)["phase"],
            "failed"
        );
        drop(gate);
    }

    #[test]
    fn startup_identity_rejects_same_owner_replacement_and_signed_out_observers() {
        let (session, node, authority) = authority();
        authority
            .observe_identity(observed_identity("first-account"))
            .unwrap();
        let old_lifetime = authority.observation_lifetime();
        let user = session
            .matching(&authority.lease, |info| info.user.clone())
            .unwrap();
        let replacement_lease = session.publish("new-token".into(), user, "password".into());
        let lock = crate::app_lock::AppLock::default();
        assert!(
            node.startup_identity(&session, &authority.lease, &lock)
                .is_err()
        );
        assert!(
            node.startup_identity(&session, &replacement_lease, &lock)
                .unwrap()
                .is_none()
        );
        assert!(
            authority
                .observe_identity(observed_identity("stale-account"))
                .is_err()
        );
        let replacement =
            RuntimeAuthority::request(session.clone(), replacement_lease, node.clone()).unwrap();
        replacement
            .observe_identity(observed_identity("new-account"))
            .unwrap();
        drop(old_lifetime);
        assert_eq!(
            startup_projection(&session, &node, &replacement)["account_id"],
            "new-account"
        );
        session.clear();
        assert!(
            node.startup_identity(&session, &replacement.lease, &lock)
                .is_err()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn startup_identity_is_observable_before_runtime_installation_and_failure_retires_it() {
        let root = tempfile::tempdir().unwrap();
        // A real durable store open fails after the authenticated observation.
        std::fs::create_dir_all(root.path().join("accounts/host-owner/names.log")).unwrap();
        let (session, node, authority) = authority();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let base = root.path().to_path_buf();
        let task_authority = authority.clone();
        let startup = tokio::spawn(async move {
            let _observation = task_authority.observation_lifetime();
            let _permit = task_authority.begin().await.unwrap();
            mesh_talk_core::node::NodeRuntime::start_configured_guarded_with_network_observed(
                mesh_talk_core::node::RuntimeConfig {
                    base_dir: &base,
                    account_id: "host-owner",
                    display_name: "Owner",
                    password: "pw",
                    discovery_port: 0,
                    post_office_enabled: false,
                    candidate_source: None,
                },
                mesh_talk_core::node::RuntimeEvents {
                    on_dm: Box::new(|_| {}),
                    on_channel: Box::new(|_| {}),
                    on_file: Box::new(|_| {}),
                    on_profile: Box::new(|_| {}),
                    on_call_signal: Box::new(|_| {}),
                },
                mesh_talk_core::node::RuntimeNetworkOptions::default(),
                move |identity| {
                    task_authority.observe_identity(identity).unwrap();
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Ok(())
                },
                |launch| launch("Owner"),
            )
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(15), entered_rx)
            .await
            .unwrap()
            .unwrap();
        let identity = startup_projection(&session, &node, &authority);
        let no_runtime = node.0.read().await.is_none();
        let denied = node.node_for_owner(&session, "host-owner").await.is_none();
        release_tx.send(()).unwrap();
        assert!(startup.await.unwrap().is_err());
        assert_eq!(identity["phase"], "identity");
        assert_eq!(identity["account_id"].as_str().unwrap().len(), 32);
        assert!(
            no_runtime && denied,
            "early observation cannot grant runtime access"
        );
        assert_eq!(
            startup_projection(&session, &node, &authority)["phase"],
            "failed"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn linked_adoption_exits_on_failure_replacement_logout_and_deadline() {
        use crate::commands::CommandError;
        use crate::linked_account::wait_for_adoption;
        for transition in ["failed", "superseded", "logout", "deadline"] {
            let (session, node, startup) = authority();
            let installation = startup.subscribe_installation().unwrap();
            let changes = session.subscribe_changes();
            let started = tokio::time::Instant::now();
            let waiter = tokio::spawn(wait_for_adoption(
                started + std::time::Duration::from_secs(60),
                installation,
                changes,
                async {
                    panic!("pending or failed installation must never apply credentials");
                },
            ));
            tokio::task::yield_now().await;
            match transition {
                "failed" => drop(startup.observation_lifetime()),
                "superseded" => {
                    node.next_lifecycle_ticket();
                }
                "logout" => session.clear(),
                _ => {}
            }
            let error = waiter.await.unwrap().unwrap_err();
            match transition {
                "failed" => assert!(error.to_string().contains("failed to start")),
                "deadline" => {
                    assert!(error.to_string().contains("pending"))
                }
                _ => assert!(matches!(error, CommandError::Authorization(_))),
            }
            let elapsed = started.elapsed().as_secs();
            assert_eq!(elapsed, if transition == "deadline" { 60 } else { 0 });
        }
    }

    #[tokio::test]
    async fn startup_identity_installation_keeps_ready_until_next_ticket() {
        let root = tempfile::tempdir().unwrap();
        let (session, node, authority) = authority();
        let lifetime = authority.observation_lifetime();
        let permit = authority.begin().await.unwrap();
        let runtime = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            "host-owner",
            "Owner",
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        authority
            .observe_identity(mesh_talk_core::node::RuntimeIdentity {
                account_id: runtime.account_id().to_owned(),
                device_id: runtime.user_id().to_owned(),
            })
            .unwrap();
        let (app, state) = publication_test_app(root.path());
        let expected = crate::reception_host::Scope {
            owner: "host-owner".into(),
            account_id: runtime.account_id().to_owned(),
            device_id: runtime.user_id().to_owned(),
            runtime_id: authority.runtime_id().unwrap(),
        };
        let (wake_tx, mut wakes) = tokio::sync::mpsc::unbounded_channel();
        app.listen("node-reception-wake", move |event| {
            let scope: crate::reception_host::Scope =
                serde_json::from_str(event.payload()).unwrap();
            let _ = wake_tx.send(scope);
        });
        assert!(
            publication::install(
                app.handle(),
                &authority,
                permit,
                runtime,
                root.path(),
                &state,
                &node,
            )
            .await
        );
        assert_eq!(
            app.state::<crate::reception_host::ReceptionHostState>()
                .scope(),
            Some(expected.clone())
        );
        assert_eq!(wakes.try_recv().unwrap(), expected);
        drop(lifetime);
        // Staging a reception snapshot must not wait for the global runtime
        // slot, even with a lifecycle writer ahead of it.
        {
            let _exclusive = node.0.write().await;
            let identity = node
                .startup_identity(
                    &session,
                    &authority.lease,
                    &crate::app_lock::AppLock::default(),
                )
                .unwrap()
                .unwrap();
            assert!(identity.matches_reception(
                &expected.owner,
                &expected.account_id,
                &expected.device_id,
                &expected.runtime_id
            ));
        }
        let installed = startup_projection(&session, &node, &authority);
        let admitted = node.node_for_owner(&session, "host-owner").await.unwrap();
        assert_eq!(installed["phase"], "ready");
        assert_eq!(installed["account_id"], admitted.account_id());
        // A late adopter sees the durable ready result immediately. Holding the
        // retired Core handle cannot keep an old installation's waiter alive.
        let installation = authority.subscribe_installation().unwrap();
        let changes = session.subscribe_changes();
        let (entered, applying) = tokio::sync::oneshot::channel();
        let waiter = tokio::spawn(crate::linked_account::wait_for_adoption(
            tokio::time::Instant::now() + std::time::Duration::from_secs(90),
            installation,
            changes,
            async {
                entered.send(()).unwrap();
                std::future::pending().await
            },
        ));
        applying.await.unwrap();
        let replacement =
            RuntimeAuthority::request(session.clone(), authority.lease.clone(), node.clone())
                .unwrap();
        assert!(matches!(
            waiter.await.unwrap(),
            Err(crate::commands::CommandError::Authorization(_))
        ));
        let pending = startup_projection(&session, &node, &replacement);
        assert_eq!(pending["phase"], "pending");
        assert!(pending.get("account_id").is_none());
        assert_ne!(installed["startup_id"], pending["startup_id"]);
        assert!(node.node_for_owner(&session, "host-owner").await.is_none());
        drop(admitted);
        node.0.write().await.take().unwrap().stop().await;
    }

    fn publication_test_app(
        root: &std::path::Path,
    ) -> (tauri::App<tauri::test::MockRuntime>, crate::state::AppState) {
        let auth = crate::services::auth_service::AuthService::new(std::sync::Arc::new(
            mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.to_owned()),
            ),
        ));
        let state = crate::state::AppState::new(auth);
        let app = tauri::test::mock_builder()
            .manage(crate::reception_host::ReceptionHostState::default())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        (app, state)
    }

    #[tokio::test]
    async fn rejected_installation_preserves_reception_scope_and_joins_waiting_producers() {
        let root = tempfile::tempdir().unwrap();
        let (session, node, authority) = authority();
        let permit = authority.begin().await.unwrap();
        let runtime = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            "host-owner",
            "Owner",
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        let (app, state) = publication_test_app(root.path());
        let reception = app.state::<crate::reception_host::ReceptionHostState>();
        let existing = crate::reception_host::Scope {
            owner: "previous".into(),
            account_id: "previous-account".into(),
            device_id: "previous-device".into(),
            runtime_id: "previous-startup".into(),
        };
        reception.install(existing.clone());
        let (wake_tx, mut wakes) = tokio::sync::mpsc::unbounded_channel();
        app.listen("node-reception-wake", move |_| {
            let _ = wake_tx.send(());
        });
        session.clear();
        assert!(authority.runtime_id().is_ok());
        let installed = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            publication::install(
                app.handle(),
                &authority,
                permit,
                runtime,
                root.path(),
                &state,
                &node,
            ),
        )
        .await
        .expect("rejected installation must join waiting producers");
        assert!(!installed);
        assert!(node.0.read().await.is_none());
        assert_eq!(reception.scope(), Some(existing));
        assert!(wakes.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn profile_repair_leaves_a_racing_commit_for_full_verification() {
        use tokio::time::{Duration, Instant};
        let (commit, mut changes) = tokio::sync::watch::channel(());
        let (stop, mut stopping) = tokio::sync::oneshot::channel();
        let repair = (Instant::now(), ProfileCheck::Repair);
        assert_eq!(
            wait_for_profile_check(&mut changes, &mut stopping, repair).await,
            Some(ProfileCheck::Repair)
        );
        // The repair already owns its turn. A later commit must survive it,
        // even if another repair is also due when the owner returns.
        commit.send(()).unwrap();
        commit.send(()).unwrap();
        assert_eq!(
            wait_for_profile_check(&mut changes, &mut stopping, repair).await,
            Some(ProfileCheck::Verify)
        );
        assert!(!changes.has_changed().unwrap());
        let retry = (
            Instant::now() + Duration::from_millis(500),
            ProfileCheck::Verify,
        );
        assert_eq!(
            wait_for_profile_check(&mut changes, &mut stopping, retry).await,
            Some(ProfileCheck::Verify)
        );
        assert!(Instant::now() >= retry.0);
        commit.send(()).unwrap();
        stop.send(()).unwrap();
        assert_eq!(
            wait_for_profile_check(&mut changes, &mut stopping, repair).await,
            None
        );
    }

    #[tokio::test]
    async fn signed_account_nickname_persists_emits_and_rejects_retired_owner() {
        let root = tempfile::tempdir().unwrap();
        let auth = crate::services::auth_service::AuthService::new(std::sync::Arc::new(
            mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
            ),
        ));
        auth.register(
            "profile-owner".into(),
            "password-a".into(),
            "fixture".into(),
        )
        .unwrap();
        auth.login("profile-owner".into(), "password-a".into())
            .unwrap();
        let state = crate::state::AppState::new(auth.clone());
        let node = crate::chat_commands::NodeState::empty();
        let lease = state.session().capture().unwrap();
        let authority =
            RuntimeAuthority::request(state.session().clone(), lease.clone(), node.clone())
                .unwrap();
        let runtime = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            lease.owner(),
            "profile-owner",
            "password-a",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        let handle = runtime.handle();
        assert!(authority.begin().await.unwrap().install(runtime).await);
        handle
            .save_account_bio_if("Bio without a nickname".into(), |commit| commit())
            .await
            .unwrap();
        let app = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        app.listen("account-profile-changed", move |event| {
            let _ =
                events.send(serde_json::from_str::<serde_json::Value>(event.payload()).unwrap());
        });
        let (_shutdown, stopping) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(reconcile_account_profile(
            app.handle().clone(),
            authority.clone(),
            state.clone(),
            node.clone(),
            handle.subscribe_own_account_profile_changes(),
            stopping,
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), received.recv())
                .await
                .is_err()
        );
        assert_eq!(
            node.0.read().await.as_ref().unwrap().display_name(),
            "profile-owner"
        );
        handle
            .set_profile_display_name("Shared account nickname")
            .unwrap();
        let event = tokio::time::timeout(std::time::Duration::from_secs(5), received.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event["user"]["display_name"], "Shared account nickname");
        assert_eq!(
            state.session().get().unwrap().user.display_name,
            "Shared account nickname"
        );
        assert_eq!(
            node.0.read().await.as_ref().unwrap().display_name(),
            "Shared account nickname"
        );
        // Retiring the authority prevents further persistence or frontend publication.
        state.session().clear();
        handle.set_profile_display_name("Retired change").unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        assert!(received.try_recv().is_err());
        let (relogged, _) = auth
            .login("profile-owner".into(), "password-a".into())
            .unwrap();
        assert_eq!(relogged.display_name, "Shared account nickname");
        node.0.write().await.take().unwrap().stop().await;
    }

    #[tokio::test]
    async fn legacy_profile_binding_migrates_once_and_preserves_signed_bio() {
        let root = tempfile::tempdir().unwrap();
        let runtime = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            "owner",
            "Original",
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        runtime
            .handle()
            .save_account_profile_if(
                "Old signed name".into(),
                "Personal signature".into(),
                |commit| commit(),
            )
            .await
            .unwrap();
        let marker =
            crate::config_store::account_path(root.path(), "owner", "profile-binding.json")
                .unwrap();
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        for invalid in [
            b"{".as_slice(),
            b"null",
            b"[]",
            br#"{"account_id":"bad"}"#,
            br#"{"version":2,"account_id":"00000000000000000000000000000000"}"#,
        ] {
            std::fs::write(&marker, invalid).unwrap();
            assert!(matches!(
                bind_account_profile(root.path(), "owner", &runtime, "Incorrect nickname"),
                Err(crate::commands::CommandError::Io(_))
            ));
            assert_eq!(std::fs::read(&marker).unwrap(), invalid);
            assert_eq!(
                runtime
                    .handle()
                    .account_profile(runtime.account_id())
                    .unwrap()
                    .unwrap()
                    .display_name,
                "Old signed name"
            );
        }
        std::fs::remove_file(&marker).unwrap();
        bind_account_profile(root.path(), "owner", &runtime, "Current desktop nickname").unwrap();
        let card = runtime
            .handle()
            .account_profile(runtime.account_id())
            .unwrap()
            .unwrap();
        assert_eq!(card.display_name, "Current desktop nickname");
        assert_eq!(card.bio, "Personal signature");
        runtime
            .handle()
            .set_profile_display_name("New signed name")
            .unwrap();
        bind_account_profile(root.path(), "owner", &runtime, "Stale desktop nickname").unwrap();
        assert_eq!(
            runtime
                .handle()
                .account_profile(runtime.account_id())
                .unwrap()
                .unwrap()
                .display_name,
            "New signed name"
        );
        runtime.stop().await;
    }

    #[tokio::test]
    async fn legacy_bound_linked_account_without_card_recovers_its_existing_nickname() {
        let root = tempfile::tempdir().unwrap();
        let runtime = legacy_linked_runtime_without_card(root.path()).await;
        let marker =
            crate::config_store::account_path(root.path(), "owner", "profile-binding.json")
                .unwrap();
        crate::config_store::write_account(&marker, &runtime.account_id()).unwrap();
        bind_account_profile(root.path(), "owner", &runtime, "Kept Mac nickname").unwrap();
        assert_eq!(
            runtime
                .handle()
                .account_profile(runtime.account_id())
                .unwrap()
                .map(|card| card.display_name),
            Some("Kept Mac nickname".into())
        );
        runtime.stop().await;
    }

    #[tokio::test]
    async fn joining_account_without_card_never_seeds_its_previous_name_on_repeated_startup() {
        let root = tempfile::tempdir().unwrap();
        let runtime = legacy_linked_runtime_without_card(root.path()).await;
        for _ in 0..2 {
            bind_account_profile(root.path(), "owner", &runtime, "Unrelated joining name").unwrap();
            assert!(
                runtime
                    .handle()
                    .account_profile(runtime.account_id())
                    .unwrap()
                    .is_none()
            );
        }
        runtime
            .handle()
            .set_profile_display_name("Imported kept account")
            .unwrap();
        bind_account_profile(root.path(), "owner", &runtime, "Unrelated joining name").unwrap();
        assert_eq!(
            runtime
                .handle()
                .account_profile(runtime.account_id())
                .unwrap()
                .unwrap()
                .display_name,
            "Imported kept account"
        );
        runtime.stop().await;
    }

    #[tokio::test]
    async fn first_bio_command_repairs_a_legacy_linked_account_without_a_profile() {
        let root = tempfile::tempdir().unwrap();
        let runtime = legacy_linked_runtime_without_card(root.path()).await;
        let account_id = runtime.account_id().to_string();
        let handle = runtime.handle();
        assert!(handle.account_profile(&account_id).unwrap().is_none());
        let auth = crate::services::auth_service::AuthService::new(std::sync::Arc::new(
            mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
            ),
        ));
        let state = crate::state::AppState::new(auth);
        let lease = state.session().publish(
            "token".into(),
            crate::services::user::User {
                user_id: "owner".into(),
                account_login_name: None,
                name: "login-name".into(),
                display_name: "Existing local name".into(),
                address: "fixture".into(),
                created_at: 0,
                last_seen: 0,
                is_online: true,
            },
            "pw".into(),
        );
        let node = crate::chat_commands::NodeState::empty();
        let authority =
            RuntimeAuthority::request(state.session().clone(), lease, node.clone()).unwrap();
        assert!(authority.begin().await.unwrap().install(runtime).await);
        let app = tauri::test::mock_builder()
            .manage(state.clone())
            .manage(node.clone())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        assert!(
            crate::account_profile::save_account_bio(
                app.state(),
                app.state(),
                "other-owner".into(),
                "Foreign edit".into(),
            )
            .await
            .is_err()
        );
        assert!(handle.account_profile(&account_id).unwrap().is_none());
        crate::account_profile::save_account_bio(
            app.state(),
            app.state(),
            "owner".into(),
            "New signature".into(),
        )
        .await
        .unwrap();
        let profile = handle.account_profile(&account_id).unwrap().unwrap();
        assert_eq!(profile.display_name, "Existing local name");
        assert_eq!(profile.bio, "New signature");
        state.session().clear();
        assert!(
            crate::account_profile::save_account_bio(
                app.state(),
                app.state(),
                "owner".into(),
                "Retired edit".into(),
            )
            .await
            .is_err()
        );
        assert_eq!(handle.account_profile(&account_id).unwrap(), Some(profile));
        node.0.write().await.take().unwrap().stop().await;
    }

    async fn legacy_linked_runtime_without_card(
        root: &std::path::Path,
    ) -> mesh_talk_core::node::NodeRuntime {
        let start = || {
            mesh_talk_core::node::NodeRuntime::start(
                root,
                "owner",
                "Existing local name",
                "pw",
                0,
                |_| {},
                |_| {},
                |_| {},
                |_| {},
                |_| {},
            )
        };
        let directory = root.join("accounts/owner");
        std::fs::create_dir_all(&directory).unwrap();
        mesh_talk_core::identity::keystore::load_or_create(
            &directory.join("identity.keystore"),
            "pw",
        )
        .unwrap();
        // Build the actual legacy linked layout before its first indexed open.
        // Published profile barriers must never be deleted to simulate no card.
        let account = mesh_talk_core::identity::account_keystore::load_or_create(
            &directory.join("account.keystore"),
            "pw",
        )
        .unwrap();
        let account_id = account.account_id();
        let other = mesh_talk_core::identity::device::DeviceIdentity::generate().public();
        let (mut roster, _) = mesh_talk_core::storage::record_log::EncryptedRecordLog::<
            mesh_talk_core::node::AccountDevice,
        >::open(
            &directory.join(format!("account-devices-{account_id}.log")),
            "pw",
            b"MTACDV",
        )
        .unwrap();
        roster
            .append(&mesh_talk_core::node::AccountDevice {
                certificate: account.certify(&other.ed25519_pub),
                public: other,
            })
            .unwrap();
        drop(roster);
        let runtime = start().await.unwrap();
        assert_eq!(runtime.handle().linked_devices().len(), 2);
        assert!(
            runtime
                .handle()
                .account_profile(runtime.account_id())
                .unwrap()
                .is_none()
        );
        runtime
    }

    #[tokio::test]
    async fn adopted_profile_binding_cannot_publish_the_joining_local_nickname() {
        let root = tempfile::tempdir().unwrap();
        let runtime = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            "owner",
            "Kept account",
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        let account_id = runtime.account_id().to_owned();
        runtime.stop().await;
        // The pairing owner persists source + joining certificates before the
        // target account keystore can be adopted. Recreate that durable boundary.
        let directory = root.path().join("accounts/owner");
        let account = mesh_talk_core::identity::account_keystore::load(
            &directory.join("account.keystore"),
            "pw",
        )
        .unwrap();
        let other = mesh_talk_core::identity::device::DeviceIdentity::generate().public();
        let (mut roster, _) = mesh_talk_core::storage::record_log::EncryptedRecordLog::<
            mesh_talk_core::node::AccountDevice,
        >::open(
            &directory.join(format!("account-devices-{account_id}.log")),
            "pw",
            b"MTACDV",
        )
        .unwrap();
        roster
            .append(&mesh_talk_core::node::AccountDevice {
                certificate: account.certify(&other.ed25519_pub),
                public: other,
            })
            .unwrap();
        drop(roster);
        let joined = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            "owner",
            "Joining local nickname",
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(joined.handle().linked_devices().len(), 2);
        bind_account_profile(root.path(), "owner", &joined, "Joining local nickname").unwrap();
        assert_eq!(
            joined
                .handle()
                .account_profile(&account_id)
                .unwrap()
                .unwrap()
                .display_name,
            "Kept account"
        );
        assert_eq!(joined.display_name(), "Kept account");
        joined.stop().await;
    }

    #[tokio::test]
    async fn host_producers_wait_for_successful_installation() {
        let (installed, ready) = tokio::sync::watch::channel(false);
        let (produced, mut receiver) = tokio::sync::mpsc::channel(1);
        let task = tokio::spawn(after_install(ready, async move {
            produced.send(()).await.unwrap();
        }));
        tokio::task::yield_now().await;
        assert!(receiver.try_recv().is_err());
        installed.send_replace(true);
        task.await.unwrap();
        assert!(receiver.try_recv().is_ok());
        let (installation, ready) = tokio::sync::watch::channel(false);
        drop(installation);
        after_install(ready, async {
            panic!("failed installation must not run host producers")
        })
        .await;
    }

    #[tokio::test]
    async fn qualified_ui_forwarder_preserves_preinstall_mixed_and_concurrent_updates() {
        use mesh_talk_core::node::DesktopUiRevisions;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let (session, node, authority) = authority();
        let app = tauri::test::mock_app();
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        let (changes, mut receiver) = tokio::sync::watch::channel(DesktopUiRevisions::default());
        let observed = *receiver.borrow_and_update();
        let inject = Arc::new(AtomicBool::new(false));
        let injection = inject.clone();
        let arrivals = changes.clone();
        app.listen("node-state-changed", move |event| {
            let event: serde_json::Value = serde_json::from_str(event.payload()).unwrap();
            let kind = event["kind"].as_str().unwrap().to_owned();
            events.send(kind.clone()).unwrap();
            if kind == "documents" && injection.swap(false, Ordering::SeqCst) {
                arrivals.send_modify(|current| {
                    current.state += 1;
                    current.sync_status += 1;
                });
            }
        });
        let (installed, ready) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(after_install(
            ready,
            forward_ui_changes(
                app.handle().clone(),
                authority.clone(),
                "account".into(),
                "device".into(),
                None,
                observed,
                receiver,
            ),
        ));
        changes.send_replace(DesktopUiRevisions {
            private_delivery: 1,
            delivery: 1,
            state: 1,
            reception: 0,
            documents: 1,
            sync_status: 1,
            read_receipts: 1,
        });
        tokio::task::yield_now().await;
        assert!(received.try_recv().is_err());
        installed.send_replace(true);
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), received.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event, "state");
        assert!(received.try_recv().is_err());
        changes.send_modify(|current| {
            current.read_receipts += 1;
            current.sync_status += 1;
        });
        for expected in ["sync_status", "read_receipts"] {
            assert_eq!(
                tokio::time::timeout(std::time::Duration::from_secs(2), received.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                expected
            );
        }
        for expected in ["private_delivery", "delivery"] {
            changes.send_modify(|current| {
                current.private_delivery += 1;
                if expected == "delivery" {
                    current.delivery += 1;
                }
            });
            assert_eq!(
                tokio::time::timeout(std::time::Duration::from_secs(2), received.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                expected
            );
            assert!(received.try_recv().is_err());
        }
        inject.store(true, Ordering::SeqCst);
        changes.send_modify(|current| current.documents += 1);
        for expected in ["documents", "state"] {
            assert_eq!(
                tokio::time::timeout(std::time::Duration::from_secs(2), received.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                expected
            );
        }
        let _replacement =
            RuntimeAuthority::request(session, authority.lease.clone(), node).unwrap();
        changes.send_modify(|current| current.sync_status += 1);
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert!(received.try_recv().is_err());
    }

    #[tokio::test]
    async fn state_invalidations_coalesce_and_stop_after_authority_replacement() {
        let (session, node, authority) = authority();
        let app = tauri::test::mock_builder()
            .manage(crate::window_visibility::MainPresentation::default())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        app.listen("node-state-changed", move |event| {
            let _ =
                events.send(serde_json::from_str::<serde_json::Value>(event.payload()).unwrap());
        });
        let (changes, receiver) = tokio::sync::watch::channel(0);
        let task = tokio::spawn(forward_state_changes(
            app.handle().clone(),
            authority.clone(),
            "account".into(),
            "device".into(),
            "files",
            None,
            receiver,
        ));
        for generation in 1..=100 {
            changes.send_replace(generation);
        }
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), received.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            event,
            serde_json::json!({"owner":"host-owner", "account_id":"account", "device_id":"device", "kind":"files"})
        );
        assert!(received.try_recv().is_err());
        let _replacement =
            RuntimeAuthority::request(session, authority.lease.clone(), node).unwrap();
        changes.send_replace(101);
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert!(received.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn roster_watch_skips_hidden_renewals_and_checks_visibility_at_dispatch() {
        use crate::window_visibility;
        use std::time::Duration;

        let (session, node, authority) = authority();
        let app = tauri::test::mock_builder()
            .manage(window_visibility::MainPresentation::default())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        #[cfg(target_os = "linux")]
        app.manage(window_visibility::HiddenPositions::default());
        let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .visible(false)
            .build()
            .unwrap();
        let window = view.as_ref().window();
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        app.listen("node-roster-changed", move |_| {
            events.send(()).unwrap();
        });
        let scope = crate::reception_host::Scope {
            owner: authority.lease.owner().to_owned(),
            account_id: "account".into(),
            device_id: "device".into(),
            runtime_id: authority.runtime_id().unwrap(),
        };
        let (changes, receiver) = tokio::sync::watch::channel(0);
        let task = tokio::spawn(forward_state_changes(
            app.handle().clone(),
            authority.clone(),
            scope.account_id.clone(),
            scope.device_id.clone(),
            "roster",
            Some(scope),
            receiver,
        ));

        // Autostart does not necessarily get a blur event.
        for i in 1..=30 {
            changes.send_replace(i);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert!(
            received.try_recv().is_err(),
            "hidden startup woke the WebView"
        );
        window_visibility::show(&window).unwrap();
        changes.send_replace(31);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), received.recv()).await,
            Ok(Some(()))
        );

        changes.send_replace(32);
        tokio::time::sleep(Duration::from_millis(500)).await;
        window_visibility::hide(&window).unwrap();
        window_visibility::observe_window_event(&window, &tauri::WindowEvent::Focused(false));
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(received.try_recv().is_err(), "an old batch crossed a hide");
        window_visibility::show(&window).unwrap();
        changes.send_replace(33);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), received.recv()).await,
            Ok(Some(()))
        );
        window_visibility::hide(&window).unwrap();
        let _replacement =
            RuntimeAuthority::request(session, authority.lease.clone(), node).unwrap();
        changes.send_replace(34);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert!(received.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn roster_watch_coalesces_outside_reception_and_rejects_retired_authority() {
        let (session, node, authority) = authority();
        let app = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        for name in [
            "node-roster-changed",
            "node-reception-wake",
            "node-state-changed",
        ] {
            let events = events.clone();
            app.listen(name, move |event| {
                let payload = serde_json::from_str::<serde_json::Value>(event.payload()).unwrap();
                let _ = events.send((name, payload));
            });
        }
        let scope = crate::reception_host::Scope {
            owner: authority.lease.owner().to_owned(),
            account_id: "account".into(),
            device_id: "device".into(),
            runtime_id: authority.runtime_id().unwrap(),
        };
        let reception = crate::reception_host::ReceptionHostState::default();
        reception.install(scope.clone());
        app.manage(reception);
        app.manage(crate::window_visibility::MainPresentation::default());
        let main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .visible(false)
            .build()
            .unwrap();
        #[cfg(target_os = "linux")]
        app.manage(crate::window_visibility::HiddenPositions::default());
        crate::window_visibility::show(&main.as_ref().window()).unwrap();
        let presentation = app.state::<crate::window_visibility::MainPresentation>();
        presentation.focus.send_replace(false);
        let start = tokio::time::Instant::now();
        let expected = serde_json::to_value(&scope).unwrap();
        let (changes, receiver) = tokio::sync::watch::channel(0);
        let task = tokio::spawn(forward_state_changes(
            app.handle().clone(),
            authority.clone(),
            scope.account_id.clone(),
            scope.device_id.clone(),
            "roster",
            Some(scope),
            receiver,
        ));
        for generation in 1..=100 {
            changes.send_replace(generation);
        }
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), received.recv())
                .await
                .unwrap(),
            Some(("node-roster-changed", expected.clone()))
        );
        use std::time::Duration;
        assert_eq!(start.elapsed(), Duration::from_secs(1));
        changes.send_replace(101);
        assert!(
            tokio::time::timeout(Duration::from_secs(2), received.recv())
                .await
                .is_err()
        );
        changes.send_replace(102);
        assert_eq!(
            received.recv().await,
            Some(("node-roster-changed", expected.clone()))
        );
        assert_eq!(start.elapsed(), Duration::from_secs(4));
        changes.send_replace(103);
        assert!(
            tokio::time::timeout(Duration::from_millis(1500), received.recv())
                .await
                .is_err()
        );
        presentation.focus.send_replace(true);
        assert_eq!(
            received.recv().await,
            Some(("node-roster-changed", expected))
        );
        assert_eq!(start.elapsed(), Duration::from_millis(5500));
        assert!(
            tokio::time::timeout(Duration::from_secs(5), received.recv())
                .await
                .is_err()
        );
        let _replacement =
            RuntimeAuthority::request(session, authority.lease.clone(), node).unwrap();
        changes.send_replace(104);
        tokio::time::timeout(std::time::Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        assert!(received.try_recv().is_err());
    }

    #[tokio::test]
    async fn channel_changes_emit_scoped_invalidations_and_stop_after_runtime_replacement() {
        let (session, node, authority) = authority();
        let app = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        app.listen("channel-changed", move |event| {
            events
                .send(serde_json::from_str::<serde_json::Value>(event.payload()).unwrap())
                .unwrap();
        });
        let (changes, receiver) = tokio::sync::broadcast::channel(4);
        let task = tokio::spawn(forward_channel_changes(
            app.handle().clone(),
            authority.clone(),
            "crypto-account".into(),
            "device".into(),
            receiver,
        ));
        changes.send(ConversationId::new([7; 32])).unwrap();
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), received.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            event,
            serde_json::json!({"owner":"host-owner", "account_id":"crypto-account",
            "device_id":"device", "channel_id":hex::encode([7; 32])})
        );
        let _replacement =
            RuntimeAuthority::request(session, authority.lease.clone(), node).unwrap();
        changes.send(ConversationId::new([8; 32])).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert!(received.try_recv().is_err());
    }

    #[tokio::test]
    async fn channel_changes_resynchronize_after_lag_and_reject_logged_out_authority() {
        let (session, _, authority) = authority();
        let app = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        app.listen("channel-changed", move |event| {
            events
                .send(serde_json::from_str::<serde_json::Value>(event.payload()).unwrap())
                .unwrap();
        });
        let (changes, receiver) = tokio::sync::broadcast::channel(1);
        changes.send(ConversationId::new([1; 32])).unwrap();
        changes.send(ConversationId::new([2; 32])).unwrap();
        let task = tokio::spawn(forward_channel_changes(
            app.handle().clone(),
            authority,
            "crypto-account".into(),
            "device".into(),
            receiver,
        ));
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), received.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(event["channel_id"].is_null());
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), received.recv())
            .await
            .unwrap()
            .unwrap();
        session.clear();
        changes.send(ConversationId::new([3; 32])).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert!(received.try_recv().is_err());
    }
}
