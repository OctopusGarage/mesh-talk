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
    net::Ipv4Addr,
    path::{Path, PathBuf},
};
use tokio::sync::watch;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    ip: Ipv4Addr,
    host: String,
    port: u16,
    origin: String,
    request_account: Option<String>,
    #[serde(default)]
    require_approval: bool,
    #[serde(default)]
    upstreams: Vec<String>,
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
        let label = self.host.strip_suffix(".local").unwrap_or_default();
        if self.upstreams.len() > 4
            || self.upstreams.iter().any(|name| {
                !name.ends_with(".json")
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    || !name.starts_with("upstream-")
            })
            || !self.ip.is_private()
            || self.port < 1024
            || label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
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
    let listener = tokio::net::TcpListener::bind((config.ip, config.port)).await?;
    let (tls, root) = lan_https::identity(&base.join(&config.host), &config.host)?;
    let (stop, mut receiver) = watch::channel(false);
    background.office_http = Some((
        stop,
        tokio::spawn(async move {
            lan_https::serve(listener, tls, router, async move {
                let _ = receiver.changed().await;
            })
            .await;
        }),
    ));
    Ok(Some((
        office,
        lan_https::OfficeListener::new(config.ip, &config.host, config.port, &root),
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

    #[test]
    fn only_a_private_listener_and_exact_origin_are_valid() {
        let mut settings = Settings {
            ip: Ipv4Addr::new(192, 168, 1, 10),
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
        settings.upstreams = vec!["upstream-a.json".into(); 5];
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
        settings.ip = Ipv4Addr::UNSPECIFIED;
        assert!(settings.validate().is_err());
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
