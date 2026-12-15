//! Register the shared LAN HTTPS listener with the desktop runtime.
use mesh_talk_core::{
    browser_gateway::https_origin,
    lan_https::{identity, serve},
    node::NodeRuntime,
};
use std::{net::Ipv4Addr, path::Path};
use tokio::{net::TcpListener, sync::watch};

pub(super) fn attach(
    runtime: &mut NodeRuntime,
    base: &Path,
    gateway: &str,
    app: &str,
    ip: Ipv4Addr,
    installed: watch::Receiver<bool>,
) {
    let Ok(url) = https_origin(gateway) else {
        return;
    };
    let (Some(host), Some(port)) = (url.domain(), url.port()) else {
        return;
    };
    let Some(label) = host.strip_suffix(".local") else {
        return;
    };
    if !ip.is_private()
        || port < 1024
        || label.is_empty()
        || label.len() > 63
        || label.starts_with('-')
        || label.ends_with('-')
        || !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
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
            let listener = TcpListener::bind((ip, port)).await.ok()?;
            let (tls, root) = tokio::task::spawn_blocking(move || identity(&dir, &host))
                .await
                .ok()?
                .ok()?;
            Some((Some(root), serve(listener, tls, router, stopped)))
        },
    );
}
