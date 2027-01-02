//! Register the shared LAN HTTPS listener with the desktop runtime.
use mesh_talk_core::{
    browser_gateway::https_origin,
    lan_https::{bind_lan, identity, serve, valid_lan_host},
    node::NodeRuntime,
};
use std::path::Path;
use tokio::sync::watch;

#[cfg(any(target_os = "macos", test))]
fn includes_preview(origins: &str) -> bool {
    origins
        .split(',')
        .any(|origin| origin == "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev")
}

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
    #[cfg(target_os = "macos")]
    let preview = includes_preview(app);
    let _ = runtime.attach_phone_service(
        base,
        gateway,
        app,
        installed,
        move |router, stopped| async move {
            #[cfg(target_os = "macos")]
            let listener = if preview {
                let requested = match std::env::var_os("MESH_TALK_PWA_LAN_IP") {
                    Some(value) => Some(value.to_str()?.parse().ok()?),
                    None => None,
                };
                mesh_talk_core::lan_https::bind_development_phone(port, requested)
                    .await
                    .ok()?
            } else {
                bind_lan(port).await.ok()?
            };
            #[cfg(not(target_os = "macos"))]
            let listener = bind_lan(port).await.ok()?;
            let (tls, root) = tokio::task::spawn_blocking(move || identity(&dir, &host))
                .await
                .ok()?
                .ok()?;
            Some((Some(root), serve(listener, tls, router, stopped)))
        },
    );
}

use crate::{commands::CommandError, config_store};
use mesh_talk_core::browser_gateway::PwaOrigins;

#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Settings {
    host: String,
    origin: String,
}

impl Settings {
    fn endpoints(&self) -> Option<(String, String)> {
        if !valid_lan_host(&self.host) {
            return None;
        }
        self.origin.parse::<PwaOrigins>().ok()?;
        Some((format!("https://{}:8877", self.host), self.origin.clone()))
    }

    fn restart_required(&self, configured: Option<(&str, &str)>) -> bool {
        self.endpoints()
            .as_ref()
            .map(|(gateway, origins)| (gateway.as_str(), origins.as_str()))
            != configured
    }
}

fn path(base: &Path, owner: &str, account: &str, device: &str) -> Option<std::path::PathBuf> {
    config_store::account_path(
        base,
        owner,
        &format!("phone-gateway-{account}-{device}.json"),
    )
}

fn managed() -> bool {
    ["MESH_TALK_PWA_URL", "MESH_TALK_PWA_ORIGIN"]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
}

pub(super) async fn endpoints(
    base: &Path,
    owner: &str,
    account: &str,
    device: &str,
) -> Option<(String, String)> {
    if managed() {
        return Some((
            std::env::var("MESH_TALK_PWA_URL").ok()?,
            std::env::var("MESH_TALK_PWA_ORIGIN").ok()?,
        ));
    }
    let file = path(base, owner, account, device)?;
    tokio::task::spawn_blocking(move || {
        config_store::read_optional_json::<Settings>(&file, 4096)
            .ok()
            .flatten()?
            .endpoints()
    })
    .await
    .ok()
    .flatten()
}

fn suggested_host() -> String {
    #[cfg(target_os = "macos")]
    let label = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "LocalHostName"])
        .output()
        .ok()
        .filter(|r| r.status.success())
        .and_then(|r| String::from_utf8(r.stdout).ok());
    #[cfg(windows)]
    let label = std::env::var("COMPUTERNAME").ok();
    #[cfg(not(any(target_os = "macos", windows)))]
    let label = std::fs::read_to_string("/etc/hostname").ok();
    let host = format!(
        "{}.local",
        label
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .trim_end_matches(".local")
    );
    if valid_lan_host(&host) {
        host
    } else {
        String::new()
    }
}

#[tauri::command]
pub(crate) async fn phone_gateway_settings(
    owner: String,
    change: Option<(String, String)>,
    password: Option<String>,
    app: tauri::State<'_, crate::state::AppState>,
    state: tauri::State<'_, crate::chat_commands::NodeState>,
) -> Result<serde_json::Value, CommandError> {
    let mut admission = crate::runtime_admission::RuntimeAdmission::capture(&app, &state, &owner)?;
    if managed() {
        if change.is_some() {
            return Err(CommandError::Validation(
                "Phone gateway is managed by the launcher".into(),
            ));
        }
        return admission.blocking(|rt, _| Ok(serde_json::json!({
            "managed": true, "running": rt.phone_gateway_origin().is_some(), "phones": rt.phone_access().map(|access| access.paired_phones())
        }))).await;
    }
    if change.is_some() {
        admission = admission
            .verify_identity(password, "change LAN phone access")
            .await?;
    }
    let suggested = if change.is_none() {
        tokio::task::spawn_blocking(suggested_host)
            .await
            .unwrap_or_default()
    } else {
        String::new()
    };
    admission
        .blocking_at_commit(move |rt, auth, revision| {
            let file = path(&crate::data_dir(), &owner, rt.account_id(), rt.user_id())
                .ok_or_else(|| CommandError::InvalidInput("Invalid phone profile".into()))?;
            let settings = if let Some((host, origin)) = change {
                let value = Settings { host, origin };
                if !(value.host.is_empty() && value.origin.is_empty())
                    && value.endpoints().is_none()
                {
                    return Err(CommandError::Validation(
                        "Expected a .local hostname and up to eight distinct HTTPS origins".into(),
                    ));
                }
                let write = config_store::prepare_account_write(&file, &value)?;
                auth.checked_at_lock_revision(rt, revision, || write.commit_durable())?;
                value
            } else {
                config_store::read_optional_json::<Settings>(&file, 4096)?.unwrap_or_default()
            };
            Ok(serde_json::json!({
                "enabled": settings.endpoints().is_some(),
                "restartRequired": settings.restart_required(rt.phone_gateway_configuration()),
                "host": if settings.host.is_empty() { suggested } else { settings.host },
                "origin": settings.origin,
                "running": rt.phone_gateway_origin().is_some(),
                "phones": rt.phone_access().map(|access| access.paired_phones()),
            }))
        })
        .await
}

#[tauri::command]
pub(crate) async fn revoke_phone_access(
    owner: String,
    device: String,
    password: Option<String>,
    app: tauri::State<'_, crate::state::AppState>,
    state: tauri::State<'_, crate::chat_commands::NodeState>,
) -> Result<bool, CommandError> {
    let admission = crate::runtime_admission::RuntimeAdmission::capture(&app, &state, &owner)?
        .verify_identity(password, "revoke phone access")
        .await?;
    // Acquire runtime ownership before grant exclusion. Retirement must not
    // wait for a reader queued behind a grant that in turn waits for the runtime.
    let slot = state.0.clone().read_owned().await;
    let rt = slot.as_ref().ok_or_else(CommandError::not_started)?;
    let access = admission.checked(rt, || {
        rt.phone_access()
            .ok_or_else(|| CommandError::Validation("Phone gateway unavailable".into()))
    })?;
    let commit = access.prepare_revocation(device).await;
    tokio::task::spawn_blocking(move || {
        let rt = slot.as_ref().ok_or_else(CommandError::not_started)?;
        admission.checked(rt, || {
            if !rt
                .phone_access()
                .is_some_and(|current| std::sync::Arc::ptr_eq(&current, &access))
            {
                return Err(CommandError::Authorization("Phone gateway changed".into()));
            }
            Ok(commit()?)
        })
    })
    .await
    .map_err(|_| CommandError::Internal("Phone revocation worker terminated".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_exact_preview_site_selects_the_development_listener() {
        let preview = "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev";
        let stable = "https://octopusgarage.github.io";
        assert!(includes_preview(preview));
        assert!(includes_preview(&format!("{stable},{preview}")));
        assert!(!includes_preview(stable));
        assert!(!includes_preview(&format!("{preview}.invalid")));
    }

    #[test]
    fn native_phone_access_requires_explicit_local_host_and_exact_origins() {
        assert!(Settings::default().endpoints().is_none());
        for (host, origin) in [
            ("pc.local", "http://app.test"),
            ("pc.local", "https://a.test,https://a.test"),
            ("pc.local", "https://a.test,http://b.test"),
            ("pc.local", "https://a.test,https://*.test"),
            ("pc.local", "https://app.test/pwa"),
            ("other.test", "https://app.test"),
        ] {
            assert!(
                Settings {
                    host: host.into(),
                    origin: origin.into()
                }
                .endpoints()
                .is_none()
            );
        }
        let value = Settings {
            host: "pc.local".into(),
            origin: "https://app.test".into(),
        };
        assert_eq!(value.endpoints().unwrap().0, "https://pc.local:8877");
        assert!(value.restart_required(None));
        let gateway = "https://pc.local:8877";
        let configured = Some((gateway, value.origin.as_str()));
        assert!(!value.restart_required(configured));
        let several = Settings {
            host: value.host.clone(),
            origin: "https://app.test,https://preview.test".into(),
        };
        assert_eq!(
            several.endpoints().unwrap(),
            (gateway.into(), several.origin.clone())
        );
        assert!(several.restart_required(configured));
        assert!(!several.restart_required(Some((gateway, &several.origin))));
        assert!(Settings::default().restart_required(configured));
        assert!(!Settings::default().restart_required(None));
        let file = |device| path(Path::new("base"), "owner", "account", device);
        assert_ne!(file("one"), file("two"));
    }
}
