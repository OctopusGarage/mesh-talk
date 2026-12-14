//! Opt-in native HTTPS for one private LAN interface. Only the public root
//! leaves this installation. The issuing key exists only during provisioning.
use axum::Router;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use mesh_talk_core::{browser_gateway::https_origin, node::NodeRuntime};
use std::{
    fs, io,
    net::Ipv4Addr,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{oneshot, watch},
    task::JoinSet,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, crypto::ring, pki_types::PrivatePkcs8KeyDer},
};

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

const ROOT: &str = "Mesh-Talk-Phone-CA.cer";
const KEY: &str = "server.pk8";
const LEAF: &str = "server.der";

fn provision(dir: &Path, host: &str) -> io::Result<()> {
    use rcgen::{
        BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer,
        KeyPair, KeyUsagePurpose,
    };
    let now = time::OffsetDateTime::now_utc();
    let mut ca = CertificateParams::new(Vec::<String>::new()).map_err(io::Error::other)?;
    ca.not_before = now - time::Duration::days(1);
    ca.not_after = now + time::Duration::days(365);
    ca.distinguished_name
        .push(DnType::CommonName, format!("Mesh Talk Phone CA ({host})"));
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let ca_key = KeyPair::generate().map_err(io::Error::other)?;
    let root = ca.self_signed(&ca_key).map_err(io::Error::other)?;
    let mut leaf = CertificateParams::new(vec![host.to_owned()]).map_err(io::Error::other)?;
    leaf.distinguished_name.push(DnType::CommonName, host);
    leaf.not_before = ca.not_before;
    leaf.not_after = ca.not_after;
    leaf.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    leaf.use_authority_key_identifier_extension = true;
    let key = KeyPair::generate().map_err(io::Error::other)?;
    let cert = leaf
        .signed_by(&key, &Issuer::new(ca, ca_key))
        .map_err(io::Error::other)?;

    let parent = dir.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let stage = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    fs::write(stage.path().join(ROOT), root.der())?;
    fs::write(stage.path().join(LEAF), cert.der())?;
    fs::write(stage.path().join(KEY), key.serialize_der())?;
    fs::set_permissions(stage.path().join(KEY), fs::Permissions::from_mode(0o600))?;
    fs::rename(stage.path(), dir)
}

fn identity(dir: &Path, host: &str) -> io::Result<(TlsAcceptor, Arc<[u8]>)> {
    if !dir.try_exists()? {
        provision(dir, host)?;
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 || !dir.join(ROOT).is_file() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let key = PrivatePkcs8KeyDer::from(fs::read(dir.join(KEY))?);
    let cert = fs::read(dir.join(LEAF))?;
    // Only the public CA that signed this listener's leaf can enter the QR.
    use std::io::Read;
    let mut root = Vec::new();
    fs::File::open(dir.join(ROOT))?
        .take(769)
        .read_to_end(&mut root)?;
    if !valid_root(&root, &cert, host) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_no_client_auth()
        .with_single_cert(vec![cert.into()], key.into())
        .map_err(io::Error::other)?;
    Ok((TlsAcceptor::from(Arc::new(config)), root.into()))
}

fn valid_root(root: &[u8], cert: &[u8], host: &str) -> bool {
    use x509_parser::parse_x509_certificate;
    if root.len() > 768 {
        return false;
    }
    let (Ok(([], ca)), Ok(([], leaf))) =
        (parse_x509_certificate(root), parse_x509_certificate(cert))
    else {
        return false;
    };
    let expected = format!("Mesh Talk Phone CA ({host})");
    ca.is_ca()
        && ca.subject() == ca.issuer()
        && ca.subject() == leaf.issuer()
        && ca
            .subject()
            .iter_common_name()
            .next()
            .and_then(|name| name.as_str().ok())
            == Some(expected.as_str())
        && ca.verify_signature(None).is_ok()
        && leaf.verify_signature(Some(ca.public_key())).is_ok()
}

async fn serve(
    listener: TcpListener,
    tls: TlsAcceptor,
    router: Router,
    mut stopped: oneshot::Receiver<()>,
) {
    let mut requests = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = &mut stopped => break,
            Some(_) = requests.join_next(), if !requests.is_empty() => {},
            accepted = listener.accept(), if requests.len() < 16 => {
                let Ok((socket, peer)) = accepted else { break };
                if !matches!(peer.ip(), std::net::IpAddr::V4(ip) if ip.is_private() || ip.is_loopback()) {continue}
                let tls = tls.clone();
                let service = TowerToHyperService::new(router.clone());
                requests.spawn(async move {
                    let Ok(Ok(stream)) = tokio::time::timeout(Duration::from_secs(4), tls.accept(socket)).await else {return};
                    let connection = hyper::server::conn::http1::Builder::new().keep_alive(false)
                        .serve_connection(TokioIo::new(stream),service);
                    let _ = tokio::time::timeout(Duration::from_secs(30),connection).await;
                });
            }
        }
    }
    requests.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn phone_tls_reuses_identity_and_rejects_wrong_hostname() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("desktop.local");
        drop(identity(&dir, "desktop.local").unwrap());
        let ca = fs::read(dir.join(ROOT)).unwrap();
        let leaf = fs::read(dir.join(LEAF)).unwrap();
        let (tls, published) = identity(&dir, "desktop.local").unwrap();
        assert_eq!(published.as_ref(), ca);
        assert!(!valid_root(&ca, &leaf, "other.local"));
        assert!(!valid_root(&leaf, &leaf, "desktop.local"));
        let other = root.path().join("another");
        provision(&other, "desktop.local").unwrap();
        assert!(!valid_root(
            &fs::read(other.join(ROOT)).unwrap(),
            &leaf,
            "desktop.local"
        ));
        assert!(!valid_root(&[0; 769], &leaf, "desktop.local"));
        assert_eq!(fs::read(dir.join(ROOT)).unwrap(), ca);
        assert_eq!(fs::read(dir.join(LEAF)).unwrap(), leaf);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        assert_eq!(
            dir.join(KEY).metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route("/v1/challenge", axum::routing::post(|| async { "ok" }));
        let (send, stop) = oneshot::channel();
        let task = tokio::spawn(serve(listener, tls, router, stop));
        let client = reqwest::Client::builder()
            .no_proxy()
            .add_root_certificate(reqwest::Certificate::from_der(&ca).unwrap())
            .resolve("desktop.local", addr)
            .resolve("another.local", addr)
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let stalled = tokio::net::TcpStream::connect(addr).await.unwrap();
        assert!(
            client
                .post("https://another.local/v1/challenge")
                .send()
                .await
                .is_err()
        );
        assert_eq!(
            client
                .post("https://desktop.local/v1/challenge")
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "ok"
        );
        send.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        drop(stalled);
        assert!(tokio::net::TcpStream::connect(addr).await.is_err());
        fs::remove_file(dir.join(KEY)).unwrap();
        assert!(identity(&dir, "desktop.local").is_err());
        assert_eq!(fs::read(dir.join(ROOT)).unwrap(), ca);
    }
}
