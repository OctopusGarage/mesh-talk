//! Opt-in, profile-owned HTTPS endpoint for an installed post office.
use super::{office_http, relay_runtime::BackgroundTasks};
use mesh_talk_core::{
    browser_gateway::PwaOrigins,
    identity::{account::AccountPublic, device::DeviceIdentity},
    lan_https,
    postoffice::{IndexedPostOffice, federation::FederationDirectory},
};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tokio::sync::watch;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    host: String,
    port: u16,
    origin: String,
    request_account: Option<String>,
    #[serde(default)]
    require_approval: bool,
    #[serde(default)]
    upstreams: Vec<String>,
}

// The optional exposure policy is separate from LAN configuration. A bad
// policy or busy proxy port disables only the extra endpoint.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Proxy {
    port: u16,
    accounts: Vec<String>,
}

async fn proxy_listener(
    base: &Path,
    router: &axum::Router,
) -> Option<(tokio::net::TcpListener, axum::Router)> {
    let path = base.join("proxy.json");
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(4097)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() > 4096 {
        return None;
    }
    let config: Proxy = serde_json::from_slice(&data).ok()?;
    if config.port < 1024 {
        return None;
    }
    let gate = office_http::ProxyAccess::new(config.accounts)?;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, config.port))
        .await
        .ok()?;
    Some((listener, router.clone().layer(axum::Extension(gate))))
}

pub(super) struct Inbox {
    require_approval: bool,
    account: String,
    path: PathBuf,
}

impl Inbox {
    pub(super) fn accepts(&self, public: [u8; 32]) -> bool {
        AccountPublic {
            ed25519_pub: public,
        }
        .account_id()
            == self.account
    }

    // A request address alone is not an approval. Only an existing
    // certified device grant for this LAN owner enables automatic enrollment.
    pub(super) fn trusts(&self, public: [u8; 32]) -> bool {
        !self.require_approval && self.accepts(public)
    }

    // One request slot per installation. Never append to the active grant file.
    pub(super) fn submit(&self, request: &[u8]) -> io::Result<()> {
        if self.path.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let mut stage = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        stage.write_all(request)?;
        stage.as_file().sync_all()?;
        stage.persist_noclobber(&self.path).map_err(|e| e.error)?;
        Ok(())
    }
}

impl Settings {
    fn validate(&self) -> io::Result<()> {
        if self.upstreams.len() > super::office_upstream::MAX_UPSTREAMS
            || self.upstreams.iter().any(|name| {
                !name.ends_with(".json")
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    || !name.starts_with("upstream-")
            })
            || self.port < 1024
            || !lan_https::valid_lan_host(&self.host)
            || self
                .request_account
                .as_ref()
                .is_some_and(|s| s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
            || self.origin.parse::<PwaOrigins>().is_err()
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(())
    }
}

type Attached = (
    std::sync::Arc<office_http::Office>,
    lan_https::OfficeListener,
    Vec<PathBuf>,
);

pub(super) async fn attach(
    background: &mut BackgroundTasks,
    keystore: &Path,
    store: IndexedPostOffice,
    identity: DeviceIdentity,
    directory: Option<FederationDirectory>,
) -> Result<Option<Attached>, Box<dyn std::error::Error>> {
    let base = keystore.with_extension("lan-office");
    if !base.try_exists()? {
        return Ok(None);
    }
    let meta = base.symlink_metadata()?;
    if !meta.is_dir() {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let owner = keystore.metadata()?.uid();
        let parent = base.parent().unwrap().metadata()?;
        if meta.mode() & 0o077 != 0
            || meta.uid() != owner
            || parent.uid() != owner
            || parent.mode() & 0o022 != 0
        {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
        }
    }
    let mut data = Vec::new();
    std::fs::File::open(base.join("config.json"))?
        .take(4097)
        .read_to_end(&mut data)?;
    if data.len() > 4096 {
        return Err(io::Error::from(io::ErrorKind::InvalidData).into());
    }
    let config: Settings = serde_json::from_slice(&data)?;
    config.validate()?;
    let origin = config.origin.parse::<PwaOrigins>()?;
    let inbox = config.request_account.map(|account| Inbox {
        require_approval: config.require_approval,
        account,
        path: base.join("pending.json"),
    });
    let (router, office) = office_http::router(
        store,
        identity,
        &base.join("grants.json"),
        directory,
        origin,
        inbox,
        None,
    )?;
    let listener = lan_https::bind_lan(config.port).await?;
    let (tls, root) = lan_https::identity(&base.join(&config.host), &config.host)?;
    let proxy = proxy_listener(&base, &router).await;
    let (stop, mut receiver) = watch::channel(false);
    background.office_http = Some((
        stop,
        tokio::spawn(async move {
            let mut proxy_stop = receiver.clone();
            let lan = lan_https::serve(listener, tls, router, async move {
                let _ = receiver.changed().await;
            });
            if let Some((listener, router)) = proxy {
                let remote = lan_https::serve_loopback(listener, router, async move {
                    let _ = proxy_stop.changed().await;
                });
                tokio::join!(lan, remote);
            } else {
                lan.await;
            }
        }),
    ));
    Ok(Some((
        office,
        lan_https::OfficeListener::new(&config.host, config.port, &root),
        config
            .upstreams
            .iter()
            .map(|name| base.join(name))
            .collect(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, net::Ipv4Addr, time::Duration};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn proxy_policy_requires_a_bounded_regular_file_and_explicit_accounts() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let path = base.join("proxy.json");
        let router = axum::Router::new();
        assert!(proxy_listener(base, &router).await.is_none());
        fs::create_dir(&path).unwrap();
        assert!(proxy_listener(base, &router).await.is_none());
        fs::remove_dir(&path).unwrap();
        let reserved = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = reserved.local_addr().unwrap().port();
        let account = "ab".repeat(32);
        let valid = json!({"port":port, "accounts":[account]}).to_string();
        drop(reserved);
        for invalid in [
            json!({"port":0, "accounts":[account]}).to_string(),
            json!({"port":port, "accounts":[]}).to_string(),
            json!({"port":port, "accounts":[account], "allow_all":true}).to_string(),
            format!("{valid:4097}"),
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(proxy_listener(base, &router).await.is_none());
        }
        fs::write(&path, format!("{valid:4096}")).unwrap();
        let (listener, _) = proxy_listener(base, &router).await.unwrap();
        assert_eq!(
            listener.local_addr().unwrap(),
            (Ipv4Addr::LOCALHOST, port).into()
        );
        assert!(proxy_listener(base, &router).await.is_none());
    }

    #[tokio::test]
    async fn busy_proxy_preserves_lan_then_both_addresses_share_identity_and_shutdown() {
        use mesh_talk_core::storage::profile::ProfileStorageLease;
        let root = tempfile::tempdir().unwrap();
        let keystore = root.path().join("identity.keystore");
        let base = keystore.with_extension("lan-office");
        fs::write(&keystore, []).unwrap();
        fs::create_dir(&base).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for dir in [root.path(), &base] {
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let identity = DeviceIdentity::generate();
        let (ed, x) = identity.secret_bytes();
        let key = hex::encode(identity.public().ed25519_pub);
        let store = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "test-password",
            identity,
        )
        .unwrap();
        let account = "ab".repeat(32);
        fs::write(
            base.join("grants.json"),
            json!([{"role":"account","account":account}]).to_string(),
        )
        .unwrap();
        let proxy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let remote = proxy.local_addr().unwrap();
        fs::write(
            base.join("proxy.json"),
            json!({"port":remote.port(), "accounts":[account]}).to_string(),
        )
        .unwrap();
        for busy in [Some(proxy), None] {
            let lan = lan_https::bind_lan(0).await.unwrap();
            let port = lan.local_addr().unwrap().port();
            let config =
                json!({"host":"office.local", "port":port, "origin":"https://chat.example"});
            fs::write(base.join("config.json"), config.to_string()).unwrap();
            let mut background = BackgroundTasks::default();
            drop(lan);
            let _attached = attach(
                &mut background,
                &keystore,
                store.clone(),
                DeviceIdentity::from_secret_bytes(ed, x),
                None,
            )
            .await
            .unwrap()
            .unwrap();
            let ca = fs::read(base.join("office.local/Mesh-Talk-Phone-CA.cer")).unwrap();
            let client = reqwest::Client::builder()
                .no_proxy()
                .tls_certs_only([reqwest::Certificate::from_der(&ca).unwrap()])
                .resolve("office.local", (Ipv4Addr::LOCALHOST, port).into())
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap();
            let identify = |url: String| {
                client
                    .post(url)
                    .header("content-type", "application/json")
                    .body(json!({"client":"01".repeat(32)}).to_string())
                    .send()
            };
            let reply = identify(format!("https://office.local:{port}/v1/identity"))
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .bytes()
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&reply).unwrap()["publicKey"],
                key
            );
            if busy.is_none() {
                let proxy_reply = identify(format!("http://{remote}/v1/identity"))
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .bytes()
                    .await
                    .unwrap();
                assert_eq!(proxy_reply, reply);
            }
            let (stop, task) = background.office_http.take().unwrap();
            stop.send(true).unwrap();
            tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap();
            assert!(
                tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                    .await
                    .is_err()
            );
            if busy.is_none() {
                assert!(tokio::net::TcpStream::connect(remote).await.is_err());
            }
        }
    }

    #[test]
    fn only_a_private_listener_and_exact_origin_are_valid() {
        let mut settings = Settings {
            host: "office.local".into(),
            port: 8878,
            origin: "https://chat.example".into(),
            request_account: None,
            require_approval: false,
            upstreams: vec!["upstream-public.json".into()],
        };
        settings.validate().unwrap();
        for bad in [
            "../upstream-a.json",
            "upstream-a/b.json",
            "grants.json",
            "upstream-a:1.json",
        ] {
            settings.upstreams = vec![bad.into()];
            assert!(settings.validate().is_err());
        }
        settings.upstreams = vec!["upstream-a.json".into(); 6];
        assert!(settings.validate().is_ok());
        settings.upstreams.push("upstream-b.json".into());
        assert!(settings.validate().is_err());
        settings.upstreams.clear();
        for bad in [
            "office.example",
            "../office.local",
            "-bad.local",
            "office.local.local",
            "a/b.local",
        ] {
            settings.host = bad.into();
            assert!(settings.validate().is_err());
        }
        settings.host = "office.local".into();
        settings.origin = "https://chat.example/path".into();
        assert!(settings.validate().is_err());
        settings.origin = "https://chat.example,https://preview.example".into();
        settings.validate().unwrap();
        let mut config = serde_json::json!({
            "host": "office.local", "port": 8878, "origin": "https://chat.example"
        });
        serde_json::from_value::<Settings>(config.clone())
            .unwrap()
            .validate()
            .unwrap();
        config["ip"] = "192.168.0.2".into();
        assert!(serde_json::from_value::<Settings>(config).is_err());
    }

    #[test]
    fn requests_are_scoped_and_never_replace_grants_or_other_requests() {
        let dir = tempfile::tempdir().unwrap();
        let mut inbox = Inbox {
            require_approval: false,
            account: AccountPublic {
                ed25519_pub: [1; 32],
            }
            .account_id(),
            path: dir.path().join("pending.json"),
        };
        assert!(inbox.trusts([1; 32]));
        assert!(!inbox.trusts([2; 32]));
        inbox.require_approval = true;
        assert!(!inbox.trusts([1; 32]));
        assert!(inbox.accepts([1; 32]));
        assert!(!inbox.accepts([2; 32]));
        inbox.submit(b"first").unwrap();
        assert_eq!(
            inbox.submit(b"other").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&inbox.path).unwrap(), b"first");
        assert!(!dir.path().join("grants.json").exists());
    }
}
