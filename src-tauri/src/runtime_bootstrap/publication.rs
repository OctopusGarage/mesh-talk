//! Installs the participant runtime and releases its subscribed desktop producers.
use super::{
    after_install, forward_channel_changes, forward_state_changes, forward_ui_changes,
    reconcile_account_profile,
};
use crate::{
    chat_commands::{NodeState, RuntimeAuthority, StartupPermit},
    state::AppState,
};
use mesh_talk_core::node::NodeRuntime;
use std::path::Path;
use tauri::{Emitter, Manager};

async fn graceful_after_install<Fut: std::future::Future<Output = ()>>(
    mut ready: tokio::sync::watch::Receiver<bool>,
    mut stopping: tokio::sync::oneshot::Receiver<()>,
    operation: impl FnOnce(tokio::sync::oneshot::Receiver<()>) -> Fut,
) {
    tokio::select! {
        biased;
        _ = &mut stopping => return,
        installed = ready.wait_for(|installed| *installed) => {
            if installed.is_err() {
                return;
            }
        },
    }
    operation(stopping).await;
}

pub(super) async fn install<R: tauri::Runtime>(
    app_handle: &tauri::AppHandle<R>,
    authority: &RuntimeAuthority,
    permit: StartupPermit,
    mut runtime: NodeRuntime,
    base_dir: &Path,
    integration_state: &AppState,
    node_handle: &NodeState,
) -> bool {
    let Ok(runtime_id) = authority.runtime_id() else {
        return false;
    };
    let reception_scope = crate::reception_host::Scope {
        owner: authority.lease.owner().to_owned(),
        account_id: runtime.account_id().to_owned(),
        device_id: runtime.user_id().to_owned(),
        runtime_id,
    };
    let receipt_head = runtime.handle().reception_head();
    let reception = app_handle.state::<crate::reception_host::ReceptionHostState>();
    // Subscribe before installing/launching the host producer so no
    // invalidation can fall between capturing the receiver and spawn.
    let (installed, installation) = tokio::sync::watch::channel(false);
    // Direct LAN TLS must be explicitly selected. Never fall back to cleartext on a bad bind.
    if let Some((gateway, origin)) = super::phone_tls::endpoints(
        base_dir,
        &reception_scope.owner,
        &reception_scope.account_id,
        &reception_scope.device_id,
    )
    .await
        && let Ok(url) = mesh_talk_core::browser_gateway::https_origin(&gateway)
    {
        let policy = app_handle
            .state::<crate::contact_policy::HiddenContactsState>()
            .inner()
            .clone();
        let owner = reception_scope.owner.clone();
        runtime.set_phone_contact_exclusions(move |node| policy.phone_exclusions(&owner, node));
        let app = app_handle.clone();
        let scope = reception_scope.clone();
        runtime.set_phone_remarks(crate::favorites::PhoneRemarks {
            state: app
                .state::<crate::favorites::FavoritesState>()
                .inner()
                .clone(),
            authority: authority.clone(),
            lock: integration_state.app_lock().clone(),
            changed: Box::new(move || {
                // A scoped invalidation only. Never put a private remark on the event bus.
                let _ = app.emit("phone-remarks-changed", &scope);
            }),
        });
        if url.domain().is_some_and(|host| host.ends_with(".local")) && url.port().is_some() {
            super::phone_tls::attach(
                &mut runtime,
                base_dir,
                &gateway,
                &origin,
                installation.clone(),
            );
        } else {
            let port = std::env::var("MESH_TALK_PWA_PORT")
                .map_or(8877, |value| value.parse().unwrap_or(0));
            let _ = runtime.attach_phone_gateway(
                base_dir,
                &gateway,
                &origin,
                port,
                installation.clone(),
            );
        }
    }
    if let Ok(cursor) = receipt_head {
        runtime.register_host_task(tokio::spawn(after_install(
            installation.clone(),
            crate::reception_host::native_alerts(
                app_handle.clone(),
                authority.clone(),
                runtime.handle(),
                cursor,
            ),
        )));
    }
    let pause_node = runtime.handle();
    runtime.register_host_task(tokio::spawn(after_install(
        installation.clone(),
        crate::tray::observe_pause(app_handle.clone(), pause_node, authority.clone()),
    )));
    let cost_node = runtime.handle();
    runtime.register_host_task(tokio::spawn(after_install(
        installation.clone(),
        crate::network_cost::observe(cost_node),
    )));
    let changes = runtime.handle().subscribe_channel_changes();
    let crypto_account_id = runtime.account_id().to_owned();
    let device_id = runtime.user_id().to_owned();
    runtime.register_host_task(tokio::spawn(after_install(
        installation.clone(),
        forward_channel_changes(
            app_handle.clone(),
            authority.clone(),
            crypto_account_id,
            device_id,
            changes,
        ),
    )));
    let (profile_shutdown, profile_stopping) = tokio::sync::oneshot::channel();
    let (login_shutdown, login_stopping) = tokio::sync::oneshot::channel();
    runtime.register_graceful_host_task(
        login_shutdown,
        tokio::spawn(graceful_after_install(
            installation.clone(),
            login_stopping,
            {
                let app = app_handle.clone();
                let root = base_dir.to_owned();
                let authority = authority.clone();
                let state = integration_state.clone();
                let node = node_handle.clone();
                move |stopping| {
                    crate::shared_account_login::reconcile(
                        app, root, authority, state, node, stopping,
                    )
                }
            },
        )),
    );
    let profile_changes = runtime.handle().subscribe_own_account_profile_changes();
    runtime.register_graceful_host_task(
        profile_shutdown,
        tokio::spawn(graceful_after_install(
            installation.clone(),
            profile_stopping,
            {
                let app = app_handle.clone();
                let authority = authority.clone();
                let state = integration_state.clone();
                let node = node_handle.clone();
                move |stopping| {
                    reconcile_account_profile(
                        app,
                        authority,
                        state,
                        node,
                        profile_changes,
                        stopping,
                    )
                }
            },
        )),
    );
    let handle = runtime.handle();
    let mut ui_changes = handle.subscribe_desktop_ui_changes();
    // Capture at subscription, before installation can delay this worker.
    // Later arrivals remain unobserved until the admitted forwarding turn.
    let observed = *ui_changes.borrow_and_update();
    runtime.register_host_task(tokio::spawn(after_install(
        installation.clone(),
        forward_ui_changes(
            app_handle.clone(),
            authority.clone(),
            runtime.account_id().to_owned(),
            runtime.user_id().to_owned(),
            handle.bounded_delivery().then(|| reception_scope.clone()),
            observed,
            ui_changes,
        ),
    )));
    for (kind, changes) in [
        ("files", handle.subscribe_file_changes()),
        ("roster", handle.subscribe_roster_changes()),
    ] {
        runtime.register_host_task(tokio::spawn(after_install(
            installation.clone(),
            forward_state_changes(
                app_handle.clone(),
                authority.clone(),
                runtime.account_id().to_owned(),
                runtime.user_id().to_owned(),
                kind,
                (kind == "roster" && handle.bounded_delivery()).then(|| reception_scope.clone()),
                changes,
            ),
        )));
    }
    if !permit
        .install_with(runtime, || reception.install(reception_scope.clone()))
        .await
    {
        return false;
    }
    installed.send_replace(true);
    crate::reception_host::invalidate(app_handle, &reception_scope);
    true
}
