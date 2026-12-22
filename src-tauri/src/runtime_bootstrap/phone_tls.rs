//! Register the shared LAN HTTPS listener with the desktop runtime.
use mesh_talk_core::{
    browser_gateway::https_origin,
    lan_https::{bind_lan, identity, serve, valid_lan_host},
    node::NodeRuntime,
};
use std::path::Path;
use tokio::sync::watch;

pub(super) fn attach(
    runtime: &mut NodeRuntime,
    base: &Path,
    gateway: &str,
    app: &str,
    installed: watch::Receiver<bool>,
) {
    let Ok(url) = https_origin(gateway) else {
        return;
    };
    let (Some(host), Some(port)) = (url.domain(), url.port()) else {
        return;
    };
    if port < 1024 || !valid_lan_host(host) {
        return;
    }
    let host = host.to_owned();
    let dir = base.join("phone-tls").join(&host);
    let _ = runtime.attach_phone_service(
        base,
        gateway,
        app,
        installed,
        move |router, stopped| async move {
            let listener = bind_lan(port).await.ok()?;
            let (tls, root) = tokio::task::spawn_blocking(move || identity(&dir, &host))
                .await
                .ok()?
                .ok()?;
            Some((Some(root), serve(listener, tls, router, stopped)))
        },
    );
}
