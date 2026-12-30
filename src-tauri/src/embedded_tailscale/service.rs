use super::{Action, Authority, Binding, Contact, Node, Result, View, failed, profile::Profile};
use crate::config_store;
use mesh_talk_core::node::{EmbeddedTailscale, TailscaleManager, TailscalePin, TailscaleStatus};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::Arc, time::Duration};

mod recovery;

enum Network {
    Starting(Box<EmbeddedTailscale>),
    Attached(TailscaleManager),
}

fn helper(expected: &str) -> Result<PathBuf> {
    let path = std::env::current_exe()
        .map_err(|_| failed())?
        .with_file_name(format!(
            "mesh-talk-net-tailscale{}",
            std::env::consts::EXE_SUFFIX
        ));
    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
        return Err(failed());
    }
    let mut file = std::fs::File::open(&path).map_err(|_| failed())?;
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest).map_err(|_| failed())?;
    if hex::encode(digest.finalize()) != expected {
        return Err(failed());
    }
    Ok(path)
}

pub(crate) fn check_package() -> bool {
    let Some(hash) = super::helper_hash() else {
        return false;
    };
    let Ok(binary) = helper(hash) else {
        return false;
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    runtime
        .block_on(EmbeddedTailscale::check_installation(&binary))
        .is_ok()
}

fn login_target(raw: &str) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(raw).map_err(|_| failed())?;
    if url.scheme() != "https"
        || url.host_str() != Some("login.tailscale.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !url.path().starts_with("/a/")
        || url.path().len() <= 3
    {
        return Err(failed());
    }
    Ok(url)
}

pub(super) struct Service {
    file: PathBuf,
    node: Arc<Node>,
    auth: Authority,
    hash: &'static str,
    #[cfg(test)]
    fixture: Option<(PathBuf, String)>,
    network: Option<Network>,
    pending: bool,
}

impl Service {
    pub fn new(file: PathBuf, node: Arc<Node>, auth: Authority, hash: &'static str) -> Self {
        Self {
            file,
            node,
            auth,
            hash,
            #[cfg(test)]
            fixture: None,
            network: None,
            pending: false,
        }
    }

    async fn load(&self) -> Result<Profile> {
        let file = self.file.clone();
        tokio::task::spawn_blocking(move || Profile::load(&file))
            .await
            .map_err(|_| failed())?
    }

    async fn save(&self, p: &Profile, revision: u64) -> Result<()> {
        let file = self.file.clone();
        let profile = p.clone();
        let write = tokio::task::spawn_blocking(move || {
            config_store::prepare_account_write(&file, &profile)
        })
        .await
        .map_err(|_| failed())?
        .map_err(|_| failed())?;
        self.auth
            .check(revision, || write.commit_durable().map_err(|_| failed()))
    }

    async fn start(&mut self) -> Result<()> {
        if self.network.is_none() {
            let hash = self.hash;
            #[cfg(test)]
            let fixture = self.fixture.clone();
            let (binary, control) = tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                if let Some((path, control)) = fixture {
                    assert!(control.starts_with("http://127.0.0.1:"));
                    return Ok((path, control));
                }
                helper(hash).map(|path| (path, String::new()))
            })
            .await
            .map_err(|_| failed())??;
            self.auth.runtime.current(|_| ()).map_err(|_| failed())?;
            let child = EmbeddedTailscale::start(
                &binary,
                &self.file.with_extension("state"),
                "mesh-talk",
                &control,
            )
            .await
            .map_err(|_| failed())?;
            self.network = Some(Network::Starting(Box::new(child)));
        }
        Ok(())
    }

    pub async fn stop(&mut self, logout: bool) -> Result<()> {
        self.pending = false;
        match self.network.take() {
            Some(Network::Starting(mut n)) if logout => n.logout().await,
            Some(Network::Starting(n)) => n.stop().await,
            Some(Network::Attached(n)) if logout => n.logout().await,
            Some(Network::Attached(n)) => n.stop().await,
            None => Ok(()),
        }
        .map_err(|_| failed())
    }

    async fn observe(&mut self, p: &Profile) -> Result<TailscaleStatus> {
        self.pending = true;
        self.start().await?;
        if let Some(Network::Starting(mut child)) =
            self.network.take_if(|n| matches!(n, Network::Starting(_)))
        {
            let status = child.status().await.map_err(|_| failed())?;
            if status.state != "Running" {
                self.network = Some(Network::Starting(child));
                self.pending = true;
                return Ok(status);
            }
            let manager = self
                .node
                .attach_tailscale(*child)
                .await
                .map_err(|_| failed())?;
            self.network = Some(Network::Attached(manager));
        }
        let Some(Network::Attached(manager)) = &mut self.network else {
            return Err(failed());
        };
        self.auth.runtime.current(|_| ()).map_err(|_| failed())?;
        match manager.restore(&p.scope, &p.pins).await {
            Ok(status) => {
                self.pending = p.scope == status.scope && manager.bindings().len() < p.pins.len();
                Ok(status)
            }
            Err(_) => {
                let _ = self.stop(false).await;
                self.pending = true;
                Err(failed())
            }
        }
    }

    pub async fn recover(&mut self) -> bool {
        let Ok(p) = self.load().await else {
            let _ = self.stop(false).await;
            return false;
        };
        if !p.enabled || self.auth.runtime.current(|_| ()).is_err() {
            let _ = self.stop(false).await;
            return false;
        }
        self.observe(&p).await.is_err() || self.pending
    }

    async fn open_login(&mut self, revision: u64) -> Result<()> {
        let Some(Network::Starting(child)) = &mut self.network else {
            return Ok(());
        };
        for _ in 0..15 {
            if let Some(raw) = child.login_url().await.map_err(|_| failed())? {
                let url = login_target(&raw)?;
                self.auth.check(revision, || Ok(()))?;
                return tauri_plugin_opener::open_url(url.as_str(), None::<&str>)
                    .map_err(|_| failed());
            }
            if child.status().await.map_err(|_| failed())?.state == "Running" {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Err(failed())
    }

    pub async fn apply(&mut self, action: Action, revision: u64) -> Result<View> {
        let mut p = match self.load().await {
            Ok(p) => p,
            Err(err) => {
                let _ = self.stop(false).await;
                if !matches!(action, Action::Logout) {
                    return Err(err);
                }
                Profile::default()
            }
        };
        self.auth.check(revision, || Ok(()))?;
        let mut probe = None;
        match &action {
            Action::Probe {
                scope,
                peer,
                device,
            } => {
                if !p.enabled
                    || p.scope != *scope
                    || !p
                        .pins
                        .iter()
                        .any(|pin| pin.peer == *peer && pin.device == *device)
                {
                    return Err(failed());
                }
                let Some(Network::Attached(manager)) = &mut self.network else {
                    return Err(failed());
                };
                self.auth.check(revision, || Ok(()))?;
                probe = Some((
                    peer,
                    device,
                    manager
                        .probe_path(peer, device)
                        .await
                        .map_err(|_| failed())?,
                ));
            }
            Action::Connect | Action::Login => {
                self.start().await?;
                if !p.enabled {
                    p.enabled = true;
                    p.configured = true;
                    if let Err(err) = self.save(&p, revision).await {
                        let _ = self.stop(false).await;
                        return Err(err);
                    }
                }
                self.pending = true;
                if matches!(action, Action::Login) {
                    self.open_login(revision).await?;
                }
            }
            Action::Disconnect | Action::Logout => {
                let logout = matches!(action, Action::Logout);
                p.enabled = false;
                if logout {
                    p.scope.clear();
                    p.pins.clear();
                }
                self.save(&p, revision).await?;
                if logout {
                    self.start().await?;
                    if let Err(err) = self.auth.check(revision, || Ok(())) {
                        let _ = self.stop(false).await;
                        return Err(err);
                    }
                }
                self.stop(logout).await?;
                if logout {
                    p = Profile::default();
                    self.save(&p, revision).await?;
                }
            }
            Action::Unbind { peer } => {
                p.pins.retain(|pin| pin.peer != *peer);
                self.save(&p, revision).await?;
                if let Some(Network::Attached(manager)) = &mut self.network {
                    manager.unbind(peer);
                }
            }
            Action::Bind {
                scope,
                peer,
                device,
                fingerprint,
            } => {
                if !p.enabled || self.network.is_none() {
                    return Err(failed());
                }
                let st = self.observe(&p).await?;
                if st.state != "Running"
                    || st.scope != *scope
                    || !st.peers.iter().any(|n| n.id == *peer)
                {
                    return Err(failed());
                }
                let pin = self
                    .node
                    .tailscale_pin(peer, device)
                    .filter(|pin| pin.fingerprint == *fingerprint)
                    .ok_or_else(failed)?;
                p.add(scope, pin)?;
                self.save(&p, revision).await?;
            }
            Action::Status => {}
        }
        let network = if p.enabled && self.network.is_some() {
            self.observe(&p).await.ok()
        } else {
            None
        };
        let scope = network
            .as_ref()
            .map(|s| s.scope.clone())
            .unwrap_or_default();
        let mismatch = !scope.is_empty() && !p.pins.is_empty() && scope != p.scope;
        let active = match &self.network {
            Some(Network::Attached(m)) => m.bindings(),
            _ => vec![],
        };
        let bindings = p
            .pins
            .into_iter()
            .map(|pin| {
                let current = !mismatch
                    && active
                        .iter()
                        .any(|(peer, device)| peer == &pin.peer && device.user_id() == pin.device);
                let path = probe
                    .take_if(|(peer, device, _)| {
                        current && *peer == &pin.peer && *device == &pin.device
                    })
                    .map(|(_, _, result)| result);
                Binding {
                    active: current,
                    peer: pin.peer,
                    device: pin.device,
                    path,
                }
            })
            .collect();
        let contacts = if scope.is_empty() {
            vec![]
        } else {
            let node = self.node.clone();
            tokio::task::spawn_blocking(move || {
                node.tailscale_contacts()
                    .into_iter()
                    .take(256)
                    .filter_map(|proof| {
                        let pin = TailscalePin::new("candidate", &proof)?;
                        Some(Contact {
                            device: pin.device,
                            name: proof.name,
                            fingerprint: pin.fingerprint,
                        })
                    })
                    .collect()
            })
            .await
            .map_err(|_| failed())?
        };
        Ok(View {
            state: network.as_ref().map_or_else(
                || {
                    if p.enabled {
                        "Error".into()
                    } else {
                        "Stopped".into()
                    }
                },
                |s| s.state.clone(),
            ),
            enabled: p.enabled,
            account: network
                .as_ref()
                .and_then(|s| s.account_label())
                .map(str::to_owned),
            enrolled: p.configured,
            network,
            scope,
            mismatch,
            contacts,
            bindings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_only_opens_native_tailscale_authentication() {
        assert!(login_target("https://login.tailscale.com/a/abc").is_ok());
        for invalid in [
            "file:///a/abc",
            "http://login.tailscale.com/a/abc",
            "https://login.tailscale.com.example.org/a/abc",
            "https://login.tailscale.com:444/a/abc",
            "https://user@login.tailscale.com/a/abc",
            "https://login.tailscale.com/admin",
        ] {
            assert!(login_target(invalid).is_err())
        }
        assert!(
            serde_json::from_str::<Action>(
                r#"{"kind":"unbind","peer":"a","url":"https://example.org/"}"#
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod recovery_tests;
