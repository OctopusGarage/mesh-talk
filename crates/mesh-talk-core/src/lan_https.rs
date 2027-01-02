//! Opt-in native HTTPS for a stable local hostname. Only the public root
//! leaves this installation. The issuing key exists only during provisioning.
use axum::Router;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::{fs, io, path::Path, sync::Arc, time::Duration};
use tokio::{net::TcpListener, task::JoinSet};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, crypto::ring, pki_types::PrivatePkcs8KeyDer},
};

pub(crate) const OFFICE_QUERY: &[u8] = b"MTLANHTTPS1";

/// The OS advertises this name via mDNS. Never pin a DNS answer at startup.
pub fn valid_lan_host(host: &str) -> bool {
    let label = host.strip_suffix(".local").unwrap_or_default();
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Both TLS and authenticated discovery check the actual endpoints on each
/// connection. DHCP changes do not invalidate the listener or certificate.
pub(crate) fn lan_pair(local: std::net::IpAddr, remote: std::net::IpAddr) -> bool {
    use std::net::IpAddr::V4;
    matches!((local.to_canonical(), remote.to_canonical()), (V4(dst), V4(src))
        if (dst.is_private() && (src.is_private() || src.is_loopback()))
            || (dst.is_loopback() && src.is_loopback()))
}

pub async fn bind_lan(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, port)).await
}

#[cfg(any(target_os = "macos", test))]
fn phone_interface(
    interfaces: &[crate::discovery::scope::LanInterface],
    requested: Option<std::net::Ipv4Addr>,
) -> io::Result<Option<std::num::NonZeroU32>> {
    let mut selected = None;
    for interface in interfaces {
        let std::net::IpAddr::V4(ip) = interface.address else {
            continue;
        };
        if !ip.is_private() || requested.is_some_and(|address| address != ip) {
            continue;
        }
        let index = interface.index.and_then(std::num::NonZeroU32::new);
        if index.is_none() || (selected.is_some() && selected != index) {
            selected = None;
            break;
        }
        selected = index;
    }
    if requested.is_some() && selected.is_none() {
        return Err(io::ErrorKind::AddrNotAvailable.into());
    }
    Ok(selected)
}

/// A USB debugging link can win the TCP handshake before the LAN checks in
/// serve() reject that connection. Restrict the development listener before
/// listen(), keeping its wildcard address so DHCP renewals still work.
#[cfg(target_os = "macos")]
pub async fn bind_development_phone(
    port: u16,
    requested: Option<std::net::Ipv4Addr>,
) -> io::Result<TcpListener> {
    let interfaces = tokio::task::spawn_blocking(crate::discovery::scope::inventory).await?;
    match phone_interface(&interfaces, requested)? {
        Some(index) => listen_on_interface(port, index),
        None => bind_lan(port).await,
    }
}

#[cfg(target_os = "macos")]
fn listen_on_interface(port: u16, index: std::num::NonZeroU32) -> io::Result<TcpListener> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket2::SockRef::from(&socket).bind_device_by_index_v4(Some(index))?;
    socket.bind((std::net::Ipv4Addr::UNSPECIFIED, port).into())?;
    socket.listen(1024)
}

// On the host itself mDNS can return 127.0.0.1 before the LAN address.
// Darwin silently drops that SYN on an interface-bound socket. Accept only
// the loopback address alongside that socket, never a second wildcard. A
// busy local port must not take down the existing LAN service.
#[cfg(target_os = "macos")]
fn scoped_loopback(listener: &TcpListener) -> Option<TcpListener> {
    let address = listener.local_addr().ok()?;
    if address.ip() != std::net::Ipv4Addr::UNSPECIFIED {
        return None;
    }
    socket2::SockRef::from(listener).device_index_v4().ok()??;
    let socket = tokio::net::TcpSocket::new_v4().ok()?;
    socket.set_reuseaddr(true).ok()?;
    socket
        .bind((std::net::Ipv4Addr::LOCALHOST, address.port()).into())
        .ok()?;
    socket.listen(32).ok()
}

/// Public listener information for authenticated clients on the bound LAN.
#[derive(Clone)]
pub struct OfficeListener {
    pub(crate) reply: Arc<[u8]>,
}

impl OfficeListener {
    pub fn new(host: &str, port: u16, root: &[u8]) -> Self {
        let mut reply = format!("https://{host}:{port}\n").into_bytes();
        reply.extend_from_slice(root);
        Self {
            reply: reply.into(),
        }
    }
}

const ROOT: &str = "Mesh-Talk-Phone-CA.cer";
const KEY: &str = "server.pk8";
const LEAF: &str = "server.der";

const SHARED_CA: &str = "Mesh Talk Phone CA (managed LAN)";

/// Generate one offline installation set. Never serialize the CA signing key.
pub fn provision_group(dir: &Path, hosts: &[String]) -> io::Result<()> {
    if !(2..=8).contains(&hosts.len())
        || hosts.iter().any(|host| !valid_lan_host(host))
        || hosts.iter().collect::<std::collections::HashSet<_>>().len() != hosts.len()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    provision(dir, hosts)
}
fn provision(dir: &Path, hosts: &[String]) -> io::Result<()> {
    if dir.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let shared = hosts.len() > 1;
    use rcgen::{
        BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer,
        KeyPair, KeyUsagePurpose,
    };
    let now = time::OffsetDateTime::now_utc();
    let mut ca = CertificateParams::new(if shared { hosts.to_vec() } else { vec![] })
        .map_err(io::Error::other)?;
    ca.not_before = now - time::Duration::days(1);
    ca.not_after = now + time::Duration::days(365);
    ca.distinguished_name.push(
        DnType::CommonName,
        if shared {
            SHARED_CA.to_owned()
        } else {
            format!("Mesh Talk Phone CA ({})", hosts[0])
        },
    );
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let ca_key = KeyPair::generate().map_err(io::Error::other)?;
    let root = ca.self_signed(&ca_key).map_err(io::Error::other)?;
    if root.der().len() > 768 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let issuer = Issuer::new(ca.clone(), ca_key);
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(true).create(parent)?;
    #[cfg(unix)]
    let stage = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    #[cfg(not(unix))]
    let stage = tempfile::tempdir_in(parent)?;
    for host in hosts {
        let dest = if shared {
            let path = stage.path().join(host);
            builder.create(&path)?;
            path
        } else {
            stage.path().to_owned()
        };
        let mut leaf = CertificateParams::new(vec![host.to_owned()]).map_err(io::Error::other)?;
        leaf.distinguished_name
            .push(DnType::CommonName, host.as_str());
        leaf.not_before = ca.not_before;
        leaf.not_after = ca.not_after;
        leaf.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        leaf.use_authority_key_identifier_extension = true;
        let key = KeyPair::generate().map_err(io::Error::other)?;
        let cert = leaf.signed_by(&key, &issuer).map_err(io::Error::other)?;

        fs::write(dest.join(ROOT), root.der())?;
        fs::write(dest.join(LEAF), cert.der())?;
        fs::write(dest.join(KEY), key.serialize_der())?;
        #[cfg(unix)]
        fs::set_permissions(dest.join(KEY), fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(stage.path(), dir)
}

pub fn identity(dir: &Path, host: &str) -> io::Result<(TlsAcceptor, Arc<[u8]>)> {
    if !dir.try_exists()? {
        provision(dir, &[host.to_owned()])?;
    }
    let meta = dir.symlink_metadata()?;
    #[cfg(unix)]
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if !meta.is_dir() || !dir.join(ROOT).is_file() {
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

pub(crate) fn issuer_for_host(
    ca: &x509_parser::certificate::X509Certificate<'_>,
    host: &str,
) -> bool {
    let Some(name) = ca
        .subject()
        .iter_common_name()
        .next()
        .and_then(|n| n.as_str().ok())
    else {
        return false;
    };
    name==format!("Mesh Talk Phone CA ({host})") || (name==SHARED_CA && ca.subject_alternative_name().ok().flatten().is_some_and(|names| {
            names.value.general_names.iter().any(|name| matches!(name, x509_parser::extensions::GeneralName::DNSName(dns) if *dns == host))
        }))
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
    ca.is_ca()
        && leaf.subject_alternative_name().ok().flatten().is_some_and(|names| {
            names.value.general_names.iter().any(|name| matches!(name, x509_parser::extensions::GeneralName::DNSName(dns) if *dns == host))
        })
        && ca.subject() == ca.issuer()
        && ca.subject() == leaf.issuer()
        && issuer_for_host(&ca,host)
        && ca.verify_signature(None).is_ok()
        && leaf.verify_signature(Some(ca.public_key())).is_ok()
}

#[derive(Clone)]
pub struct SocketLifetime(pub tokio::sync::watch::Receiver<()>);

pub async fn serve(
    listener: TcpListener,
    tls: TlsAcceptor,
    router: Router,
    stopped: impl std::future::Future,
) {
    serve_bound(listener, Some(tls), router, stopped).await;
}

/// A reverse proxy is a separate ingress. Never accept plaintext on a LAN socket.
pub async fn serve_loopback(
    listener: TcpListener,
    router: Router,
    stopped: impl std::future::Future,
) {
    if listener.local_addr().is_ok_and(|a| a.ip().is_loopback()) {
        serve_bound(listener, None, router, stopped).await;
    }
}

async fn serve_bound(
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
    router: Router,
    stopped: impl std::future::Future,
) {
    tokio::pin!(stopped);
    let mut requests = JoinSet::new();
    let (_lifetime, shutdown) = tokio::sync::watch::channel(());
    // Disabling keep-alive on the HTTP builder overwrites Connection on
    // 101 responses too. Close ordinary requests without breaking upgrades.
    async fn close_http(mut response: axum::response::Response) -> axum::response::Response {
        use axum::http::{HeaderValue, StatusCode, header};
        if response.status() != StatusCode::SWITCHING_PROTOCOLS {
            response
                .headers_mut()
                .insert(header::CONNECTION, HeaderValue::from_static("close"));
        }
        response
    }
    let router = router
        .layer(axum::Extension(SocketLifetime(shutdown)))
        .layer(axum::middleware::map_response(close_http));
    #[cfg(target_os = "macos")]
    let loopback = tls.as_ref().and_then(|_| scoped_loopback(&listener));
    // Both paths must share the same session, TLS checks, shutdown and
    // admission limit. TcpListener::accept is cancellation safe.
    let accept = || async {
        #[cfg(target_os = "macos")]
        if let Some(local) = &loopback {
            return tokio::select! {
                incoming = listener.accept() => incoming,
                incoming = local.accept() => incoming,
            };
        }
        listener.accept().await
    };
    loop {
        tokio::select! {
            biased;
            _ = &mut stopped => break,
            Some(_) = requests.join_next(), if !requests.is_empty() => {},
            accepted = accept(), if requests.len() < 16 => {
                let Ok((socket, peer)) = accepted else { break };
                if tls.is_some() {
                    if !socket.local_addr().is_ok_and(|local| lan_pair(local.ip(), peer.ip())) {continue}
                } else if !peer.ip().is_loopback() {continue}
                let tls = tls.clone();
                let service = TowerToHyperService::new(router.clone());
                requests.spawn(async move {
                    async fn http(stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,service:TowerToHyperService<Router>) {
                        let connection = hyper::server::conn::http1::Builder::new()
                            .serve_connection(TokioIo::new(stream),service).with_upgrades();
                        let _ = tokio::time::timeout(Duration::from_secs(30),connection).await;
                    }
                    if let Some(tls)=tls {
                        if let Ok(Ok(stream)) = tokio::time::timeout(Duration::from_secs(4), tls.accept(socket)).await {
                            http(stream,service).await;
                        }
                    } else {
                        http(socket,service).await;
                    }
                });
            }
        }
    }
    requests.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn development_phone_ignores_usb_and_never_guesses_between_lans() {
        let entry = |address: &str, index| crate::discovery::scope::LanInterface {
            address: address.parse().unwrap(),
            prefix: 24,
            index: Some(index),
        };
        let mut interfaces = vec![
            entry("169.254.4.5", 7),
            entry("fe80::1", 7),
            entry("203.0.113.1", 9),
        ];
        assert_eq!(phone_interface(&interfaces, None).unwrap(), None);
        interfaces.extend([entry("192.168.1.7", 4), entry("192.168.1.8", 4)]);
        let wifi = std::num::NonZeroU32::new(4);
        assert_eq!(phone_interface(&interfaces, None).unwrap(), wifi);
        interfaces.push(entry("10.0.0.3", 5));
        assert_eq!(phone_interface(&interfaces, None).unwrap(), None);
        let requested = |ip: &str| Some(ip.parse().unwrap());
        assert_eq!(
            phone_interface(&interfaces, requested("192.168.1.8")).unwrap(),
            wifi
        );
        for ip in ["169.254.4.5", "203.0.113.1", "192.168.1.10", "127.0.0.1"] {
            assert!(phone_interface(&interfaces, requested(ip)).is_err());
        }
        interfaces.push(entry("192.168.1.8", 6));
        assert!(phone_interface(&interfaces, requested("192.168.1.8")).is_err());
        assert!(!lan_pair(
            "169.254.1.2".parse().unwrap(),
            "169.254.1.3".parse().unwrap()
        ));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn development_phone_scopes_the_listening_socket_before_accept() {
        let index = if_addrs::get_if_addrs()
            .unwrap()
            .into_iter()
            .find(|iface| iface.ip() == std::net::Ipv4Addr::LOCALHOST)
            .and_then(|iface| iface.index)
            .and_then(std::num::NonZeroU32::new)
            .unwrap();
        let listener = listen_on_interface(0, index).unwrap();
        assert_eq!(
            socket2::SockRef::from(&listener).device_index_v4().unwrap(),
            Some(index)
        );
        let addr = listener.local_addr().unwrap();
        assert!(addr.ip().is_unspecified());
        let client = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, addr.port()));
        let (client, (server, _)) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::try_join!(client, listener.accept())
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(client.local_addr().unwrap(), server.peer_addr().unwrap());
        let local = scoped_loopback(&listener).expect("scoped listener must cover this Mac");
        let endpoint = local.local_addr().unwrap();
        assert_eq!(endpoint.ip(), std::net::Ipv4Addr::LOCALHOST);
        assert_eq!(endpoint.port(), addr.port());
        assert!(scoped_loopback(&local).is_none());
        assert!(scoped_loopback(&listener).is_none(), "occupied local port");
        let (client, (server, _)) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::try_join!(tokio::net::TcpStream::connect(endpoint), local.accept())
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(client.local_addr().unwrap(), server.peer_addr().unwrap());
        assert!(lan_pair(endpoint.ip(), server.peer_addr().unwrap().ip()));
        drop(local);
        drop(listener);
        assert!(scoped_loopback(&bind_lan(0).await.unwrap()).is_none());
        assert_eq!(
            socket2::SockRef::from(&bind_lan(0).await.unwrap())
                .device_index_v4()
                .unwrap(),
            None
        );
    }

    #[test]
    fn managed_lan_shares_only_the_root_and_preserves_existing_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("set");
        let hosts = ["pc.local".to_owned(), "office.local".to_owned()];
        assert!(provision_group(&dir, &["../oops.local".into(), hosts[1].clone()]).is_err());
        provision_group(&dir, &hosts).unwrap();
        let [pc, office] = hosts.clone().map(|host| dir.join(host));
        let (_, ca) = identity(&pc, &hosts[0]).unwrap();
        let (_, other) = identity(&office, &hosts[1]).unwrap();
        assert_eq!(ca, other);
        assert_ne!(
            fs::read(pc.join(KEY)).unwrap(),
            fs::read(office.join(KEY)).unwrap()
        );
        assert!(identity(&office, &hosts[0]).is_err());
        assert!(provision_group(&dir, &hosts).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        assert_eq!(fs::read_dir(&pc).unwrap().count(), 3);
    }

    #[test]
    fn lan_endpoint_follows_private_address_changes_and_rejects_public_interfaces() {
        let ip = |s: &str| s.parse().unwrap();
        for local in [
            "192.168.0.2",
            "192.168.0.156",
            "10.0.0.12",
            "::ffff:172.16.0.1",
        ] {
            assert!(lan_pair(ip(local), ip("192.168.0.55")));
            assert!(!lan_pair(ip(local), ip("203.0.113.1")));
        }
        for local in ["0.0.0.0", "203.0.113.1", "100.64.0.1", "::1", "127.0.0.1"] {
            assert!(!lan_pair(ip(local), ip("192.168.0.55")));
        }
    }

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
        provision(&other, &["desktop.local".into()]).unwrap();
        assert!(!valid_root(
            &fs::read(other.join(ROOT)).unwrap(),
            &leaf,
            "desktop.local"
        ));
        assert!(!valid_root(&[0; 769], &leaf, "desktop.local"));
        assert_eq!(fs::read(dir.join(ROOT)).unwrap(), ca);
        assert_eq!(fs::read(dir.join(LEAF)).unwrap(), leaf);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        #[cfg(unix)]
        assert_eq!(
            dir.join(KEY).metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        let listener = bind_lan(0).await.unwrap();
        let mut addr = listener.local_addr().unwrap();
        assert!(addr.ip().is_unspecified());
        addr.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
        let router = Router::new()
            .route("/v1/challenge", axum::routing::post(|| async { "ok" }))
            .route(
                "/v1/events",
                axum::routing::get(
                    |lifetime: axum::Extension<SocketLifetime>,
                     ws: axum::extract::ws::WebSocketUpgrade| async move {
                        ws.on_upgrade(move |socket| async move {
                            let (_tx, rx) = tokio::sync::mpsc::channel(1);
                            crate::browser_gateway::serve_events(socket, Some(lifetime), rx).await;
                        })
                    },
                ),
            );
        let (send, stop) = tokio::sync::oneshot::channel();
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
        // Exercise the actual LAN TLS stack, including Hyper upgrade support.
        use tokio::io::AsyncReadExt;
        let response = client
            .get("https://desktop.local/v1/events")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 101);
        let mut stream = response.upgrade().await.unwrap();
        let mut frame = [0u8; 14];
        tokio::time::timeout(Duration::from_secs(2), stream.read_exact(&mut frame))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&frame, b"\x81\x0cheartbeat-v1");
        send.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        let end = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut frame))
            .await
            .expect("upgraded connection survived shutdown");
        assert!(matches!(end, Ok(0) | Err(_)));
        drop(stalled);
        assert!(tokio::net::TcpStream::connect(addr).await.is_err());
        fs::remove_file(dir.join(KEY)).unwrap();
        assert!(identity(&dir, "desktop.local").is_err());
        assert_eq!(fs::read(dir.join(ROOT)).unwrap(), ca);
    }
}
