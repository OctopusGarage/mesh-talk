//! `mesh-talk-node`: a thin CLI over the `node` API — loads a
//! persistent identity, runs signed-announce LAN discovery and a TCP listener,
//! and drives 1:1 DMs, channels, and file transfers from a line-based REPL
//! (`/peers`, `/msg <prefix> <text>`, `/account-msg <account-id> <text>`, `/history <prefix>`,
//! `/probe <ip:discovery-port>`,
//! `/channel-new <name> <member-prefix>...`, `/channel-msg <chan-id-prefix> <text>`,
//! `/channel-replica <chan-id-prefix> on|off`,
//! `/verify-peer <full-device-fingerprint>`,
//! `/sendfile <peer-prefix> <path>`, `/quit`), printing inbound DMs, channel
//! messages, and files as they arrive.

use clap::Parser;
use mesh_talk_core::browser_gateway;
use mesh_talk_core::discovery::{Announce, PeerRecord, Roster, UserId};
use mesh_talk_core::identity::device::DeviceIdentity;
use mesh_talk_core::node::{
    DEFAULT_DISCOVERY_PORT, Node, ParticipantConfig, ParticipantRuntime, PreparedParticipant,
    discovery_socket,
};
use mesh_talk_core::postoffice::IndexedPostOffice;
use mesh_talk_core::postoffice::federation::{
    FederationDirectory, IndexedRelayEndpoint, IndexedRelayTrust,
};
use mesh_talk_core::storage::profile::ProfileStorageLease;
use mesh_talk_core::transport::net::POST_OFFICE_DISCOVERY_PORT;
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
#[path = "mesh-talk-node/federation_config.rs"]
mod federation_config;
#[path = "mesh-talk-node/federation_runtime.rs"]
mod federation_runtime;
#[path = "mesh-talk-node/file_saves.rs"]
mod file_saves;
#[path = "mesh-talk-node/network_config.rs"]
mod network_config;
#[path = "mesh-talk-node/office_http.rs"]
mod office_http;
#[path = "mesh-talk-node/office_lan.rs"]
mod office_lan;
#[path = "mesh-talk-node/office_snapshot.rs"]
mod office_snapshot;
#[path = "mesh-talk-node/office_upstream.rs"]
mod office_upstream;
#[path = "mesh-talk-node/reception.rs"]
mod reception;
#[path = "mesh-talk-node/relay_runtime.rs"]
mod relay_runtime;
#[path = "mesh-talk-node/service_output.rs"]
mod service_output;
use federation_config::{FederationSeed, parse_fingerprint};
use federation_runtime::run_federation_loop;

#[derive(Parser, Debug)]
#[command(
    name = "mesh-talk-node",
    about = "Mesh-Talk node (serverless E2E LAN DM)"
)]
struct Args {
    /// Loopback browser API port. Publish with a trusted HTTPS reverse proxy.
    #[arg(long, requires = "pwa_url", conflicts_with_all = ["post_office", "drive_only"])]
    pwa_port: Option<u16>,
    /// Public HTTPS origin forwarding to the loopback browser API.
    #[arg(long, requires = "pwa_port", value_parser = browser_gateway::https_origin)]
    pwa_url: Option<url::Url>,
    /// Comma-separated exact HTTPS PWA origins (at most eight).
    #[arg(long, default_value = "https://octopusgarage.github.io")]
    pwa_origin: browser_gateway::PwaOrigins,
    /// Loopback HTTPS-proxied opaque mailbox API for a dedicated post office.
    #[arg(long, requires_all = ["office_http_grants","post_office"])]
    office_http_port: Option<u16>,
    /// JSON array of account policies and restricted mailbox grants.
    #[arg(long, requires = "office_http_port")]
    office_http_grants: Option<std::path::PathBuf>,
    /// Use independently scoped custody for public browser accounts.
    #[arg(long, requires = "office_http_port")]
    office_http_public: bool,
    /// Private one-line VAPID JSON for native public mailbox alerts.
    #[arg(long, requires = "office_http_public")]
    office_push_file: Option<std::path::PathBuf>,
    /// Approved upstream settings file. Repeat for up to four distinct public offices.
    #[arg(long, requires = "post_office")]
    office_upstream: Vec<std::path::PathBuf>,
    /// Path to the encrypted identity keystore (created if absent).
    #[arg(long)]
    keystore: String,
    /// Password that encrypts the keystore. Prefer --password-file for a service.
    #[arg(
        long,
        required_unless_present = "password_file",
        conflicts_with = "password_file"
    )]
    password: Option<String>,
    /// Read the keystore password from a private regular file (mode 0600 on Unix).
    #[arg(long, conflicts_with = "password")]
    password_file: Option<std::path::PathBuf>,
    /// Display name advertised to peers.
    #[arg(long)]
    name: String,
    /// TCP listener: OS-assigned for clients, 47479 for post offices; 0 explicitly selects a test port.
    #[arg(
        long,
        default_value_t = 0,
        default_value_if("post_office", "true", "47479")
    )]
    port: u16,
    /// UDP discovery port: desktop 47474, post office 47478. Custom ports need explicit probes.
    #[arg(long, default_value_t = DEFAULT_DISCOVERY_PORT, default_value_if("post_office", "true", "47478"))]
    discovery_port: u16,
    /// Passively observe one installed relay (full device ID@UDP port) during isolated LAN tests.
    #[arg(long, conflicts_with_all = ["post_office", "drive_only"], value_parser = parse_observed_relay)]
    observe_lan_relay: Option<(String, u16)>,
    /// Also discover and announce on the LAN's shared port when the relay's
    /// routed discovery port differs (for example, when a desktop app shares the host).
    #[arg(long, requires = "post_office", value_parser = clap::value_parser!(u16).range(1..))]
    lan_announce_port: Option<u16>,
    #[arg(long, help = format!(
        "Run a durable store-and-forward post office without a DM REPL (indexed_mib={})",
        IndexedPostOffice::INDEXED_MIB
    ))]
    post_office: bool,
    /// Serve only the configured Drive library and vault, without discovery or a mailbox.
    #[arg(long, conflicts_with = "post_office")]
    drive_only: Option<std::path::PathBuf>,
    /// Explicit read-only Drive publications and permitted device IDs.
    #[arg(long, requires = "post_office")]
    drive_config: Option<std::path::PathBuf>,
    /// Opt in to UDP conference fanout for enrolled Noise device identities.
    #[arg(long, requires = "post_office")]
    voice_fanout_config: Option<std::path::PathBuf>,
    /// Private JSON path for issuing site TURN credentials to enrolled devices.
    #[arg(long, requires = "post_office")]
    turn_issuer_config: Option<std::path::PathBuf>,
    /// Private directory for bounded service output (provisioned by the installer).
    #[arg(long, requires = "post_office")]
    service_log_dir: Option<std::path::PathBuf>,
    /// Share this public node with an opted-in post-office bridge directory.
    #[arg(long)]
    bridge_discovery: bool,
    /// Disclose this device's originating post office to directory viewers.
    #[arg(long, requires = "bridge_discovery")]
    share_discovery_origin: bool,
    /// Preferred bridge relay fingerprint; other verified relays remain fallbacks.
    #[arg(long, requires = "bridge_discovery", value_parser = parse_fingerprint)]
    bridge_hub_id: Option<String>,
    /// Serve an opt-in bridge directory alongside the post-office mailbox.
    #[arg(long, requires = "post_office")]
    bridge: bool,
    /// Equal federation relay seed: <full-fingerprint>@<routed-ip>:<discovery-udp-port>.
    /// Repeat the same peer list on every relay; LAN addresses are discovered automatically.
    #[arg(long = "federation-peer", requires_all = ["post_office", "bridge"])]
    federation_peers: Vec<FederationSeed>,
    /// Public relay trust manifest. Changes take effect after restarting this relay.
    #[arg(long, requires_all = ["post_office", "bridge"], conflicts_with = "federation_peers")]
    federation_config: Option<std::path::PathBuf>,
    /// Public operator-approved network policy. Enables automatic member discovery.
    #[arg(long, requires_all = ["post_office", "relay_membership"], conflicts_with_all = ["federation_config", "federation_peers"])]
    relay_network: Option<std::path::PathBuf>,
    /// Authority-signed membership bound to this relay's persistent device identity.
    #[arg(long, requires = "relay_network")]
    relay_membership: Option<std::path::PathBuf>,
    /// Optional routed discovery seed; membership, not this route, authorizes exchange.
    #[arg(long = "relay-seed", requires = "relay_network")]
    relay_seeds: Vec<FederationSeed>,
}

/// Account addressing is explicit: a full crypto account id, never a local
/// login UUID or device-id prefix. Preserve spaces inside the message body.
fn parse_account_message(input: &str) -> Result<(&str, &str), String> {
    let usage = || "usage: /account-msg <account-id> <text>".to_string();
    let (account, text) = input.trim().split_once(' ').ok_or_else(usage)?;
    let text = text.trim_start();
    if account.len() != 32
        || !account
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || text.is_empty()
    {
        return Err(usage());
    }
    Ok((account, text))
}

async fn send_account_command(node: &Arc<Node>, input: &str) -> Result<(), String> {
    let (account, text) = parse_account_message(input)?;
    node.send_to_account(account, text.as_bytes(), None)
        .await
        .map_err(|error| error.to_string())
}

/// Why a `/msg` prefix did not resolve to exactly one peer.
#[derive(Debug, PartialEq, Eq)]
enum ResolveError {
    NotFound,
    Ambiguous(usize),
}

fn parse_observed_relay(value: &str) -> Result<(String, u16), String> {
    let (id, port) = value.split_once('@').ok_or("expected device ID@port")?;
    Ok((
        parse_fingerprint(id)?,
        port.parse::<std::num::NonZeroU16>()
            .map_err(|_| "invalid relay port")?
            .get(),
    ))
}

fn relay_observer_socket(port: u16) -> std::io::Result<tokio::net::UdpSocket> {
    #[cfg(unix)]
    {
        use mesh_talk_core::transport::net::{
            DISCOVERY_MULTICAST_GROUP, join_discovery_group_all_ifaces,
        };
        use socket2::{Domain, Socket, Type};
        // A wildcard bind could steal unicast discovery replies from the desktop.
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
        socket.set_reuse_address(true)?;
        socket.set_reuse_port(true)?;
        socket.bind(&std::net::SocketAddr::from((DISCOVERY_MULTICAST_GROUP, port)).into())?;
        socket.set_nonblocking(true)?;
        let socket = tokio::net::UdpSocket::from_std(socket.into())?;
        join_discovery_group_all_ifaces(&socket);
        Ok(socket)
    }
    #[cfg(not(unix))]
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        format!("multicast-only observation on port {port} requires Unix"),
    ))
}

/// Resolve a `/msg` recipient by a `user_id` PREFIX against a roster snapshot.
/// Returns the unique matching peer's full `user_id`, or an error if zero or
/// more than one peer matches.
fn resolve_recipient(peers: &[PeerRecord], prefix: &str) -> Result<UserId, ResolveError> {
    let matches: Vec<UserId> = peers
        .iter()
        .map(|p| p.public.user_id())
        .filter(|uid| uid.starts_with(prefix))
        .collect();
    match matches.len() {
        0 => Err(ResolveError::NotFound),
        1 => Ok(matches.into_iter().next().expect("len checked == 1")),
        n => Err(ResolveError::Ambiguous(n)),
    }
}

fn verified_peer_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("verified-dm-peers")
}

fn canonical_verified_peer(fingerprint: &str) -> Option<String> {
    (fingerprint.len() == 32 && fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| fingerprint.to_ascii_lowercase())
}

fn load_verified_peers(path: &std::path::Path) -> BTreeSet<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(canonical_verified_peer)
        .collect()
}

fn save_verified_peers(path: &std::path::Path, peers: &BTreeSet<String>) -> std::io::Result<()> {
    use std::io::Write;
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().unwrap_or(std::path::Path::new(".")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    for peer in peers {
        writeln!(file, "{peer}")?;
    }
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Write one line to stdout and FLUSH it. Piped stdout is block-buffered, so a
/// bare `println!` would not reach a parent process promptly — every
/// rig-observable line must go through here.
fn emit(line: &str) {
    if service_output::record(line) {
        return;
    }
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

impl Args {
    fn apply_discovery_defaults(&mut self) {
        // Managed-role defaults retain LAN visibility. An explicitly isolated
        // custom discovery port must not silently publish onto the real LAN.
        if self.post_office
            && self.discovery_port == POST_OFFICE_DISCOVERY_PORT
            && self.lan_announce_port.is_none()
        {
            self.lan_announce_port = Some(DEFAULT_DISCOVERY_PORT);
        }
    }
}

use mesh_talk_core::postoffice::diagnostics::{
    CHANNEL_FANOUT_TARGET, HEALTH_TARGET, PHYSICAL_WORK_TARGET,
};
use mesh_talk_core::storage::SQL_WORK_TARGET;

struct NodeLogger {
    managed: bool,
    trace_work: bool,
}

impl log::Log for NodeLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        match (metadata.target(), metadata.level()) {
            (HEALTH_TARGET, log::Level::Info | log::Level::Warn | log::Level::Error) => {
                self.managed
            }
            (SQL_WORK_TARGET, log::Level::Info)
            | (PHYSICAL_WORK_TARGET | CHANNEL_FANOUT_TARGET, log::Level::Debug) => self.trace_work,
            _ => false,
        }
    }
    fn log(&self, record: &log::Record<'_>) {
        self.route(record, emit);
    }
    fn flush(&self) {}
}

impl NodeLogger {
    fn route(&self, record: &log::Record<'_>, write: impl FnOnce(&str)) {
        use log::Log;
        if self.enabled(record.metadata()) {
            if record.target() == HEALTH_TARGET {
                write(&service_output::health_line(record.level(), *record.args()));
            } else {
                write(&record.args().to_string());
            }
        }
    }
}

fn trace_work_enabled() -> bool {
    std::env::var_os("MESH_TALK_TRACE_WORK").as_deref() == Some(std::ffi::OsStr::new("1"))
}

fn initialize_node_logger() {
    let trace_work = trace_work_enabled();
    let managed = service_output::managed();
    if !managed && !trace_work {
        return;
    }
    static LOGGER: std::sync::OnceLock<NodeLogger> = std::sync::OnceLock::new();
    let installed = log::set_logger(LOGGER.get_or_init(|| NodeLogger {
        managed,
        trace_work,
    }))
    .is_ok();
    if installed {
        log::set_max_level(if trace_work {
            log::LevelFilter::Debug
        } else {
            log::LevelFilter::Info
        });
    }
    if trace_work {
        emit(&format!(
            "work_observer logger_installed={} static_max={} runtime_max={}",
            installed,
            log::STATIC_MAX_LEVEL,
            log::max_level()
        ));
        log::info!(target: SQL_WORK_TARGET, "sql-write-work diagnostic_probe=true");
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let result = Box::pin(run()).await;
    if let Err(error) = &result
        && service_output::managed()
    {
        let category = service_output::exit_category(error.as_ref());
        emit(&service_output::health_line(
            log::Level::Error,
            format_args!("operation=service_exit {category}"),
        ));
        return Err(category.into());
    }
    result
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("office-snapshot")) {
        office_snapshot::run_cli(std::env::args_os().skip(1))?;
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("federation")) {
        return federation_config::run_cli();
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("network")) {
        return network_config::run_cli();
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("lan-certificates")) {
        #[derive(Parser)]
        #[command(
            about = "Create a new private directory of per-host TLS identities with one shared LAN CA"
        )]
        struct Certificates {
            directory: std::path::PathBuf,
            #[arg(num_args=2..=8,required=true)]
            hosts: Vec<String>,
        }
        let args = Certificates::parse_from(std::env::args_os().skip(1));
        mesh_talk_core::lan_https::provision_group(&args.directory, &args.hosts)?;
        return Ok(());
    }
    let mut args = Args::parse();
    if args.post_office {
        service_output::initialize(args.service_log_dir.take());
    }
    initialize_node_logger();
    let observer = args
        .observe_lan_relay
        .take()
        .map(|(id, port)| {
            if matches!(
                args.discovery_port,
                0 | DEFAULT_DISCOVERY_PORT | POST_OFFICE_DISCOVERY_PORT
            ) || args.discovery_port == port
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "relay observation requires an isolated discovery port",
                ));
            }
            Ok((relay_observer_socket(port)?, id))
        })
        .transpose()?;
    args.apply_discovery_defaults();
    if let Some(path) = args.federation_config.as_deref() {
        args.federation_peers = federation_config::load(path)?;
    }
    let network_configuration = if let Some(path) = args.relay_network.as_deref() {
        let policy = network_config::load_policy(path)?;
        let membership = network_config::load_membership(
            args.relay_membership
                .as_deref()
                .expect("Clap requires membership"),
        )?;
        membership.verify_approval(&policy, mesh_talk_core::postoffice::network::unix_now())?;
        args.bridge = true;
        Some((policy, membership))
    } else {
        None
    };
    if let Some(path) = args.password_file.as_deref() {
        args.password = Some(read_password_file(path)?);
    }

    // Fail fast if another CLI node is already using this keystore's data dir (the GUI is
    // guarded by single_instance; the CLI isn't). Held for the process lifetime via Drop.
    let data_dir = std::path::Path::new(&args.keystore)
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .to_path_buf();
    let data_dir_lock = ProfileStorageLease::acquire(&data_dir)?;

    if args.post_office {
        return Box::pin(run_post_office(args, network_configuration, data_dir_lock)).await;
    }
    let password = args
        .password
        .as_deref()
        .expect("Clap requires a password source");

    // Persistent identity (created on first run).
    data_dir_lock.validate_identity_sources(std::path::Path::new(&args.keystore))?;
    let identity = mesh_talk_core::identity::keystore::load_or_create(
        std::path::Path::new(&args.keystore),
        password,
    )?;
    if let Some(path) = args.drive_only {
        let service = mesh_talk_core::postoffice::DriveService::load(&path)?;
        let listener = mesh_talk_core::node::bind_dual_stack_listener(args.port).await?;
        let signals = relay_runtime::ShutdownSignals::install()?;
        let public = identity.public();
        println!(
            "drive_public_key={}{} port={}",
            hex::encode(public.ed25519_pub),
            hex::encode(public.x25519_pub),
            listener.local_addr()?.port()
        );
        return Ok(relay_runtime::drive_only(listener, identity, service, signals).await?);
    }
    let user_id = identity.public().user_id();

    // Persistent cross-device account key (sibling of the device keystore).
    let account_path = std::path::Path::new(&args.keystore)
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("account.keystore");
    let account =
        mesh_talk_core::identity::account_keystore::load_or_create(&account_path, password)?;

    // TCP listener for peer connections; dual-stack (IPv6 + IPv4-mapped, falling back to
    // IPv4) so the node is reachable over IPv6/link-local too. Resolve the actual port.
    let listener = mesh_talk_core::node::bind_dual_stack_listener(args.port).await?;
    let tcp_port = listener.local_addr()?.port();

    // Build the signed announce (borrows identity) BEFORE moving identity into the node.
    let announce = Announce::new_with_account(&identity, &account, args.name.clone(), tcp_port);

    // Shared roster (discovery writes it; the node + REPL read it) and the node.
    let roster: Arc<Mutex<Roster>> = Arc::new(Mutex::new(Roster::default()));
    // Derive log paths from the keystore path (sibling files, same directory).
    let keystore_path = std::path::Path::new(&args.keystore);
    let data_dir = keystore_path.parent().unwrap_or(std::path::Path::new("."));
    let log_path = data_dir.join("messages.log");
    let sent_path = data_dir.join("sent.log");
    let node = Node::open_bounded_with_profile_lease(
        data_dir_lock,
        mesh_talk_core::node::BoundedNodeOpenRequest {
            identity,
            account,
            roster: Arc::clone(&roster),
            log_path: &log_path,
            sent_path: &sent_path,
            password,
        },
    )?;
    node.set_profile_display_name(&args.name)?;
    let verified_path = verified_peer_path(data_dir);
    let mut verified_peers = load_verified_peers(&verified_path);
    node.replace_verified_dm_pull_peers(verified_peers.iter().cloned().collect());
    let visibility = Arc::new(mesh_talk_core::discovery::DiscoveryVisibility::new(false));
    node.configure_privacy(data_dir, password, &announce, visibility.clone())?;
    node.set_bridge_discovery_enabled(args.bridge_discovery);
    node.set_origin_sharing_enabled(args.share_discovery_origin)
        .await;
    node.set_bridge_hub_id(args.bridge_hub_id.as_deref())
        .expect("clap validated the bridge hub fingerprint");

    let mut participant = PreparedParticipant::prepare(
        Arc::clone(&node),
        listener,
        visibility.clone(),
        ParticipantConfig {
            discovery_port: args.discovery_port,
            candidate_source: None,
        },
    )?
    .launch(&args.name);

    if let Some((socket, id)) = observer {
        participant.register_host_task(tokio::spawn(
            mesh_talk_core::discovery::service::observe_lan_relay(
                socket,
                roster.clone(),
                user_id.clone(),
                visibility,
                id,
            ),
        ));
    }

    let mut browser_access = None;
    if let Some(port) = args.pwa_port {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        let access = Arc::new(mesh_talk_core::node::BrowserAccess::open(
            node.clone(),
            &args
                .pwa_url
                .as_ref()
                .ok_or("missing phone gateway URL")?
                .origin()
                .ascii_serialization(),
        )?);
        browser_access = Some(access.clone());
        let router = browser_gateway::router(access, args.pwa_origin.clone());
        emit(&format!(
            "browser gateway listening on {}",
            listener.local_addr()?
        ));
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        participant.register_graceful_host_task(
            shutdown,
            tokio::spawn(async move {
                if axum::serve(listener, router)
                    .with_graceful_shutdown(async {
                        let _ = stopped.await;
                    })
                    .await
                    .is_err()
                {
                    emit("browser gateway stopped after a listener error");
                }
            }),
        );
    }

    // Enroll both fixed consumers before either can retire a shared prefix.
    let output_cursor =
        node.reception_resume(mesh_talk_core::node::ReceptionConsumer::CliOutput)?;
    let save_cursor =
        node.reception_resume(mesh_talk_core::node::ReceptionConsumer::CliAutosave)?;
    participant.register_host_task(tokio::spawn(reception::output(
        node.clone(),
        output_cursor,
        emit,
        participant.blocking_work(),
    )));
    participant.register_host_task(tokio::spawn(file_saves::run_bounded(
        node.clone(),
        data_dir.to_path_buf(),
        save_cursor,
        emit,
        participant.blocking_work(),
    )));

    emit(&format!(
        "node {user_id} listening on tcp/{tcp_port}, discovery udp/{}",
        args.discovery_port
    ));

    // Line-based REPL on stdin.
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let input_result = loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        };
        let line = line.trim();
        if line == "/quit" {
            break Ok(());
        } else if let Some(id) = line.strip_prefix("/pwa-revoke ") {
            if let (Some(access), Some(device)) =
                (&browser_access, canonical_verified_peer(id.trim()))
            {
                match access.revoke(&device).await {
                    Ok(true) => emit("browser gateway access revoked"),
                    Ok(false) => emit("no browser grant for this device"),
                    Err(_) => emit("could not persist browser grant revocation"),
                }
            } else {
                emit("usage: /pwa-revoke <full-device-fingerprint> on an enabled gateway");
            }
        } else if line == "/pwa-invite" {
            if let Some(url) = args.pwa_url.as_ref().filter(|_| !service_output::managed()) {
                let invitation = serde_json::json!({
                    "version": 1,
                    "gateway": url.origin().ascii_serialization(),
                    "source": announce.public(),
                    "account": announce.account_cert.as_ref().expect("own signed account").account_ed25519_pub,
                    "code": node.start_browser_linking(),
                });
                emit(&invitation.to_string());
            } else {
                emit("browser pairing requires an interactive gateway");
            }
        } else if line == "/peers" {
            let peers = match node.cached_peer_snapshot_async().await {
                Ok(peers) => peers,
                Err(_) => {
                    emit("peer identity cache failed; retry discovery");
                    continue;
                }
            };
            if peers.is_empty() {
                emit("(no peers yet)");
            } else {
                for p in peers {
                    emit(&format!(
                        "peer {} {} {}",
                        p.public.user_id(),
                        p.name,
                        p.addr
                    ));
                }
            }
        } else if let Some(endpoint) = line.strip_prefix("/probe ") {
            match endpoint.parse::<SocketAddr>() {
                Ok(endpoint) => match participant.probe_endpoint(endpoint).await {
                    Ok(()) => emit(&format!("discovery query sent to {endpoint}")),
                    Err(error) => emit(&format!("discovery query failed: {error}")),
                },
                Err(_) => emit("usage: /probe <ip:discovery-port>"),
            }
        } else if line == "/probe" {
            emit("usage: /probe <ip:discovery-port>");
        } else if let Some(fingerprint) = line.strip_prefix("/verify-peer ") {
            let fingerprint = fingerprint.trim();
            let Some(fingerprint) = canonical_verified_peer(fingerprint) else {
                emit(
                    "usage: /verify-peer <full-device-fingerprint> (compare it out of band first)",
                );
                continue;
            };
            let mut next = verified_peers.clone();
            next.insert(fingerprint);
            match save_verified_peers(&verified_path, &next) {
                Ok(()) => {
                    verified_peers = next;
                    node.replace_verified_dm_pull_peers(verified_peers.iter().cloned().collect());
                    emit("peer verified for automatic DM recovery");
                }
                Err(error) => emit(&format!("could not save verification: {error}")),
            }
        } else if line == "/verify-peer" {
            emit("usage: /verify-peer <full-device-fingerprint> (compare it out of band first)");
        } else if let Some(rest) = line.strip_prefix("/msg ") {
            handle_msg(&mut participant, &node, &roster, rest);
        } else if let Some(rest) = line.strip_prefix("/account-msg ") {
            let node = node.clone();
            let rest = rest.to_string();
            participant.register_host_task(tokio::spawn(async move {
                match send_account_command(&node, &rest).await {
                    Ok(()) => emit("account message sent"),
                    Err(error) => emit(&format!("account send failed: {error}")),
                }
            }));
        } else if line == "/account-msg" {
            emit("usage: /account-msg <account-id> <text>");
        } else if let Some(rest) = line.strip_prefix("/history ") {
            handle_history(&node, &roster, rest);
        } else if line == "/history" {
            emit("usage: /history <user_id-prefix> [n]");
        } else if let Some(rest) = line.strip_prefix("/channel-new ") {
            handle_channel_new(&mut participant, &node, &roster, rest);
        } else if let Some(rest) = line.strip_prefix("/channel-msg ") {
            handle_channel_msg(&mut participant, &node, rest);
        } else if let Some(rest) = line.strip_prefix("/channel-replica ") {
            handle_channel_replica(&mut participant, &node, rest);
        } else if let Some(rest) = line.strip_prefix("/sendfile ") {
            handle_sendfile(&mut participant, &node, &roster, rest);
        } else if let Some((accept, rest)) = line
            .strip_prefix("/receive ")
            .map(|id| (true, id))
            .or_else(|| line.strip_prefix("/decline ").map(|id| (false, id)))
        {
            let result = hex::decode(rest).ok().and_then(|bytes| {
                <[u8; 32]>::try_from(bytes.as_slice())
                    .ok()
                    .map(mesh_talk_core::eventlog::ConversationId::new)
            });
            match result {
                Some(file) => match node.decide_attachment(file, accept) {
                    Ok(()) => emit(if accept {
                        "file approved"
                    } else {
                        "file declined"
                    }),
                    Err(error) => emit(&format!("file decision failed: {error}")),
                },
                None => emit("usage: /receive <file-id> or /decline <file-id>"),
            }
        } else if !line.is_empty() {
            emit(
                "commands: /peers, /probe <ip:discovery-port>, /verify-peer <full-device-fingerprint>, /msg <user_id-prefix> <text>, /account-msg <account-id> <text>, /history <user_id-prefix> [n], /channel-new <name> <member-prefix>..., /channel-msg <chan-id-prefix> <text>, /channel-replica <chan-id-prefix> on|off, /sendfile <peer-prefix> <path>, /receive <file-id>, /decline <file-id>, /quit",
            );
        }
    };
    participant.stop().await;
    input_result?;
    Ok(())
}

fn read_password_file(path: &std::path::Path) -> std::io::Result<String> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "password file must be a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "password file must be readable only by its owner (mode 0600)",
            ));
        }
    }
    let password = std::fs::read_to_string(path)?;
    let password = password.trim_end_matches(['\r', '\n']);
    if password.is_empty() || password.chars().any(|ch| matches!(ch, '\r' | '\n' | '\0')) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "password file must contain one nonempty line",
        ));
    }
    Ok(password.to_string())
}

/// Receive signed LAN announcements as well as announcing on the shared port.
/// The routed listener remains on its dedicated discovery port.
fn spawn_relay_lan_discovery(
    lan_port: u16,
    routed_port: u16,
    roster: Arc<Mutex<Roster>>,
    announce: mesh_talk_core::discovery::service::SharedAnnounce,
    user_id: String,
) -> std::io::Result<Vec<tokio::task::JoinHandle<()>>> {
    if lan_port == routed_port {
        return Ok(Vec::new());
    }
    let shared_socket = Arc::new(discovery_socket(lan_port)?);
    Ok(
        mesh_talk_core::discovery::service::spawn_discovery_with_trigger(
            shared_socket,
            roster,
            announce,
            user_id,
            lan_port,
            None,
        ),
    )
}

/// Run as a post office: load the identity, advertise the post-office role,
/// serve the indexed encrypted relay under one owned shutdown supervisor.
/// Tooling should poll the startup line rather than assume a fixed unlock time.
async fn run_post_office(
    args: Args,
    network_configuration: Option<(
        mesh_talk_core::postoffice::network::NetworkPolicy,
        mesh_talk_core::postoffice::network::NetworkMembership,
    )>,
    lease: ProfileStorageLease,
) -> Result<(), Box<dyn std::error::Error>> {
    let password = args
        .password
        .as_deref()
        .expect("Clap requires a password source");
    lease.validate_identity_sources(std::path::Path::new(&args.keystore))?;
    let identity = mesh_talk_core::identity::keystore::load_or_create(
        std::path::Path::new(&args.keystore),
        password,
    )?;
    let user_id = identity.public().user_id();
    let network = network_configuration
        .map(|(policy, membership)| {
            mesh_talk_core::postoffice::network::RelayNetwork::new(
                policy,
                membership,
                &identity.public(),
                mesh_talk_core::postoffice::network::unix_now(),
            )
        })
        .transpose()?;

    // Persistent cross-device account key (sibling of the device keystore).
    let account_path = std::path::Path::new(&args.keystore)
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("account.keystore");
    let account =
        mesh_talk_core::identity::account_keystore::load_or_create(&account_path, password)?;

    let listener = mesh_talk_core::node::bind_dual_stack_listener(args.port).await?;
    let tcp_port = listener.local_addr()?.port();

    // The relay advertises the post-office role.
    let announce =
        Announce::new_post_office_with_account(&identity, &account, args.name.clone(), tcp_port);

    // Two identity copies: one is moved into the durable PostOffice, one is used
    // for the Noise handshake in the accept loop (same keypair, different owner).
    let (ed, x) = identity.secret_bytes();
    let transport_identity = DeviceIdentity::from_secret_bytes(ed, x);
    let relay_path = std::path::Path::new(&args.keystore)
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("relay.log");
    let mut store = IndexedPostOffice::open_with_lease(lease, &relay_path, password, identity)?;
    if service_output::take_activity_request() {
        store.enable_activity_observation();
    }
    let public_custody = args
        .office_http_public
        .then(|| store.enable_public_custody())
        .transpose()?;
    // Install real service signals before announcing readiness or spawning work.
    let signals = relay_runtime::ShutdownSignals::install()?;
    let mut background = relay_runtime::BackgroundTasks::default();
    // Discovery: advertise ourselves (and harmlessly track peers) on the shared socket.
    let roster: Arc<Mutex<Roster>> = Arc::new(Mutex::new(Roster::default()));
    let socket = Arc::new(discovery_socket(args.discovery_port)?);
    let shared_announce = mesh_talk_core::discovery::service::shared_announce(&announce);
    let discovery_identity = DeviceIdentity::from_secret_bytes(ed, x);
    background.handles.extend(
        mesh_talk_core::discovery::service::spawn_discovery_with_routed(
            Arc::clone(&socket),
            Arc::clone(&roster),
            Arc::clone(&shared_announce),
            user_id.clone(),
            args.discovery_port,
            None,
            Arc::new(mesh_talk_core::discovery::DiscoveryVisibility::default()),
            Some(Arc::new(
                mesh_talk_core::discovery::service::RoutedDiscovery::new(Arc::new(
                    move |nonce, announce| {
                        mesh_talk_core::discovery::query::encode_response(
                            nonce,
                            announce,
                            &discovery_identity,
                        )
                    },
                )),
            )),
        ),
    );
    if let Some(port) = args.lan_announce_port {
        background.handles.extend(spawn_relay_lan_discovery(
            port,
            args.discovery_port,
            Arc::clone(&roster),
            shared_announce,
            user_id.clone(),
        )?);
    }

    let federation_enabled =
        network.is_some() || args.federation_config.is_some() || !args.federation_peers.is_empty();
    let directory = if federation_enabled || args.bridge {
        let directory = FederationDirectory::new();
        directory.set_office_name(&args.name);
        directory.set_office_public(transport_identity.public());
        Some(directory)
    } else {
        None
    };
    let trust = network.clone().map(IndexedRelayTrust::Network).or_else(|| {
        federation_enabled.then(|| {
            IndexedRelayTrust::Pinned(Arc::new(
                args.federation_peers
                    .iter()
                    .map(|seed| seed.id.clone())
                    .collect(),
            ))
        })
    });
    let endpoint = IndexedRelayEndpoint::new(store.clone(), directory.clone(), trust);
    let endpoint = match args.turn_issuer_config.as_deref() {
        Some(path) => endpoint.with_turn_issuer(path)?,
        None => endpoint,
    };
    let mut lan_listener = None;
    let mut upstreams = args.office_upstream.clone();
    let local_office = if let (Some(port), Some(grants)) =
        (args.office_http_port, args.office_http_grants.as_ref())
    {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        let (router, office) = office_http::router(
            store.clone(),
            DeviceIdentity::from_secret_bytes(ed, x),
            grants,
            directory.clone(),
            args.pwa_origin.clone(),
            None,
            public_custody,
        )?;
        if let Some(issuer) = endpoint.turn_issuer() {
            office.turn.get_or_init(|| issuer);
        }
        if let Some(path) = &args.office_push_file {
            office.configure_push(path)?;
        }
        let sender = office.clone();
        let (stop, mut receiver) = tokio::sync::watch::channel(false);
        let mut push_stop = receiver.clone();
        background.office_http = Some((
            stop,
            tokio::spawn(async move {
                let server = async move {
                    let _ = axum::serve(listener, router)
                        .with_graceful_shutdown(async move {
                            let _ = receiver.wait_for(|stop| *stop).await;
                        })
                        .await;
                };
                tokio::pin!(server);
                tokio::select! {
                    _=&mut server=>return,
                    _=sender.run_push()=>{},
                    _=push_stop.wait_for(|stop|*stop)=>{},
                }
                server.await;
            }),
        ));
        Some(office)
    } else {
        match office_lan::attach(
            &mut background,
            std::path::Path::new(&args.keystore),
            store.clone(),
            DeviceIdentity::from_secret_bytes(ed, x),
            directory.clone(),
        )
        .await
        {
            Ok(office) => office.map(|(office, listener, configured)| {
                upstreams.extend(configured);
                office
                    .lan_directory
                    .get_or_init(|| mesh_talk_core::node::LanOfficeDirectory::new(roster.clone()));
                lan_listener = Some(listener);
                office
            }),
            Err(_) => {
                // A stale interface after DHCP changes must not take federation offline.
                emit("operation=lan_office_start state=unavailable");
                None
            }
        }
    };
    if !upstreams.is_empty() {
        let connectors =
            office_upstream::OfficeConnector::open_all(&upstreams, ed, x, &store, local_office)?;
        let (stop, rx) = tokio::sync::watch::channel(false);
        background.upstream_stop = Some(stop);
        for connector in connectors {
            background.office_upstreams.spawn(connector.run(rx.clone()));
        }
    }

    let endpoint = endpoint.with_lan_listener(lan_listener);
    let endpoint = match args.drive_config.as_deref() {
        Some(path) => endpoint.with_drive_config(path)?,
        None => endpoint,
    };
    let endpoint = match args.voice_fanout_config.as_deref() {
        Some(path) => endpoint.with_conference_config(path)?,
        None => endpoint,
    };
    let outgoing_endpoint = endpoint.clone();
    let outgoing_store = store.clone();
    let seeds = if network.is_some() {
        args.relay_seeds
    } else {
        args.federation_peers
    };
    let outgoing = async move {
        if let Some(directory) = directory.filter(|_| federation_enabled) {
            run_federation_loop(
                roster,
                seeds,
                DeviceIdentity::from_secret_bytes(ed, x),
                outgoing_store,
                directory,
                network,
                outgoing_endpoint,
            )
            .await
        } else {
            std::future::pending().await
        }
    };
    if service_output::managed() {
        emit(&service_output::health_line(
            log::Level::Info,
            format_args!("operation=service_start state=listening"),
        ));
        // Installers require the exact readiness line above. Keep the build
        // budget separate so an update can be checked without opening storage.
        emit(&service_output::health_line(
            log::Level::Info,
            format_args!(
                "operation=relay_budget indexed_mib={}",
                IndexedPostOffice::INDEXED_MIB
            ),
        ));
    } else {
        emit(&format!(
            "post-office {user_id} listening on tcp/{tcp_port}, discovery udp/{}",
            args.discovery_port
        ));
    }
    if federation_enabled {
        emit("post-office federation ready; software integrity not attested");
    }
    relay_runtime::run(
        store,
        endpoint,
        transport_identity,
        listener,
        outgoing,
        background,
        signals,
    )
    .await
}

/// Parse and dispatch a `/msg <prefix> <text>` command: resolve the recipient
/// against the current roster, then send the DM on a spawned task so the REPL
/// stays responsive while the dial + sync round runs.
fn handle_msg(
    participant: &mut ParticipantRuntime,
    node: &Arc<Node>,
    roster: &Arc<Mutex<Roster>>,
    rest: &str,
) {
    let mut parts = rest.splitn(2, ' ');
    let prefix = parts.next().unwrap_or("").trim();
    let text = parts.next().unwrap_or("").to_string();
    if prefix.is_empty() || text.is_empty() {
        emit("usage: /msg <user_id-prefix> <text>");
        return;
    }
    let peers = roster.lock().expect("roster mutex not poisoned").peers();
    match resolve_recipient(&peers, prefix) {
        Ok(uid) => {
            let node = Arc::clone(node);
            participant.register_host_task(tokio::spawn(async move {
                if let Err(e) = node.send_dm(&uid, text.as_bytes()).await {
                    emit(&format!("send failed: {e}"));
                }
            }));
        }
        Err(ResolveError::NotFound) => emit(&format!("no peer matches prefix '{prefix}'")),
        Err(ResolveError::Ambiguous(n)) => {
            emit(&format!("'{prefix}' matches {n} peers; be more specific"))
        }
    }
}

/// Parse and dispatch `/history <peer-prefix> [n]`: resolve the peer, then print
/// the last n (default 20) messages of that DM, both directions, oldest first.
fn handle_history(node: &Arc<Node>, roster: &Arc<Mutex<Roster>>, rest: &str) {
    let mut parts = rest.split_whitespace();
    let prefix = parts.next().unwrap_or("");
    let limit: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(20);
    if prefix.is_empty() {
        emit("usage: /history <user_id-prefix> [n]");
        return;
    }
    // Resolve the peer under the roster lock, then DROP the lock before calling
    // into the node (which locks the roster again — std Mutex is not reentrant).
    let peer = {
        let roster = roster.lock().expect("roster mutex not poisoned");
        let peers = roster.peers();
        match resolve_recipient(&peers, prefix) {
            Ok(uid) => roster.get(&uid).cloned(),
            Err(ResolveError::NotFound) => {
                emit(&format!("no peer matches prefix '{prefix}'"));
                return;
            }
            Err(ResolveError::Ambiguous(n)) => {
                emit(&format!("'{prefix}' matches {n} peers; be more specific"));
                return;
            }
        }
    };
    let Some(peer) = peer else {
        emit("peer vanished from roster");
        return;
    };
    let entries = match node.dm_history(&peer.public, limit) {
        Ok(entries) => entries,
        Err(error) => {
            emit(&format!("history unavailable: {error}"));
            return;
        }
    };
    if entries.is_empty() {
        emit("(no history)");
        return;
    }
    for e in entries {
        let text = String::from_utf8_lossy(&e.text);
        emit(&format!("[{}] {}: {text}", e.wall_clock, e.who));
    }
}

/// Parse and dispatch `/channel-new <name> <member-prefix>...`: resolve peers to
/// include as members, create the channel (the creator is added automatically),
/// then print the new channel id (hex). Runs on a spawned task (create distributes
/// sender keys to members over the network).
fn handle_channel_new(
    participant: &mut ParticipantRuntime,
    node: &Arc<Node>,
    roster: &Arc<Mutex<Roster>>,
    rest: &str,
) {
    let mut parts = rest.split_whitespace();
    let name = parts.next().unwrap_or("").to_string();
    let prefixes: Vec<_> = parts.collect();
    if name.is_empty() || prefixes.is_empty() {
        emit("usage: /channel-new <name> <member-prefix>...");
        return;
    }
    // Resolve members under the roster lock, then DROP it before the async call
    // (the node locks the roster again; std Mutex is not reentrant).
    let members = {
        let roster = roster.lock().expect("roster mutex not poisoned");
        let peers = roster.peers();
        let mut members = Vec::new();
        for prefix in prefixes {
            match resolve_recipient(&peers, prefix) {
                Ok(uid) => {
                    let Some(peer) = roster.get(&uid) else {
                        emit("peer vanished from roster");
                        return;
                    };
                    members.push(peer.public.clone());
                }
                Err(ResolveError::NotFound) => {
                    emit(&format!("no peer matches prefix '{prefix}'"));
                    return;
                }
                Err(ResolveError::Ambiguous(n)) => {
                    emit(&format!("'{prefix}' matches {n} peers; be more specific"));
                    return;
                }
            }
        }
        members
    };
    let node = Arc::clone(node);
    participant.register_host_task(tokio::spawn(async move {
        match node.create_channel(&name, members).await {
            Ok(id) => emit(&format!("channel {} created", hex::encode(id.as_bytes()))),
            Err(e) => emit(&format!("channel create failed: {e}")),
        }
    }));
}

/// Parse and dispatch `/channel-msg <chan-id-prefix> <text>`: resolve the channel by a
/// hex-id prefix against the node's known channels, then send the message on a spawned
/// task so the REPL stays responsive while distribution runs.
fn handle_channel_msg(participant: &mut ParticipantRuntime, node: &Arc<Node>, rest: &str) {
    let mut parts = rest.splitn(2, ' ');
    let prefix = parts.next().unwrap_or("").trim().to_string();
    let text = parts.next().unwrap_or("").to_string();
    if prefix.is_empty() || text.is_empty() {
        emit("usage: /channel-msg <chan-id-prefix> <text>");
        return;
    }
    let channels = match node.list_channels() {
        Ok(channels) => channels,
        Err(error) => {
            emit(&format!("channel list unavailable: {error}"));
            return;
        }
    };
    let matches: Vec<_> = channels
        .into_iter()
        .filter(|c| hex::encode(c.id.as_bytes()).starts_with(&prefix))
        .map(|c| c.id)
        .collect();
    let channel = match matches.len() {
        0 => {
            emit(&format!("no channel matches prefix '{prefix}'"));
            return;
        }
        1 => matches[0],
        n => {
            emit(&format!(
                "'{prefix}' matches {n} channels; be more specific"
            ));
            return;
        }
    };
    let node = Arc::clone(node);
    participant.register_host_task(tokio::spawn(async move {
        if let Err(e) = node.send_channel_message(channel, text.as_bytes()).await {
            emit(&format!("channel send failed: {e}"));
        }
    }));
}

fn parse_replica_command(rest: &str) -> Option<(&str, bool)> {
    let mut parts = rest.split_whitespace();
    let prefix = parts.next()?;
    let enabled = match parts.next()? {
        "on" => true,
        "off" => false,
        _ => return None,
    };
    parts.next().is_none().then_some((prefix, enabled))
}

fn handle_channel_replica(participant: &mut ParticipantRuntime, node: &Arc<Node>, rest: &str) {
    let Some((prefix, enabled)) = parse_replica_command(rest) else {
        emit("usage: /channel-replica <chan-id-prefix> on|off");
        return;
    };
    let channels = match node.list_channels() {
        Ok(channels) => channels,
        Err(error) => {
            emit(&format!("channel list unavailable: {error}"));
            return;
        }
    };
    let matches: Vec<_> = channels
        .into_iter()
        .filter(|channel| hex::encode(channel.id.as_bytes()).starts_with(prefix))
        .map(|channel| channel.id)
        .collect();
    let channel = match matches.as_slice() {
        [] => {
            emit(&format!("no channel matches prefix '{prefix}'"));
            return;
        }
        [channel] => *channel,
        _ => {
            emit(&format!(
                "'{prefix}' matches {} channels; be more specific",
                matches.len()
            ));
            return;
        }
    };
    let node = Arc::clone(node);
    participant.register_host_task(tokio::spawn(async move {
        match node.set_channel_replica_enabled(channel, enabled).await {
            Ok(()) => emit(&format!(
                "channel {} replica {}",
                hex::encode(channel.as_bytes()),
                if enabled { "enabled" } else { "disabled" }
            )),
            Err(error) => emit(&format!("channel replica change failed: {error}")),
        }
    }));
}

/// Parse and dispatch `/sendfile <peer-prefix> <path>`: resolve the recipient and send
/// the file at `path` on a spawned task (streamed seal + dial + sync round).
fn handle_sendfile(
    participant: &mut ParticipantRuntime,
    node: &Arc<Node>,
    roster: &Arc<Mutex<Roster>>,
    rest: &str,
) {
    let mut parts = rest.splitn(2, ' ');
    let prefix = parts.next().unwrap_or("").trim().to_string();
    let path = parts.next().unwrap_or("").trim().to_string();
    if prefix.is_empty() || path.is_empty() {
        emit("usage: /sendfile <peer-prefix> <path>");
        return;
    }
    let peers = roster.lock().expect("roster mutex not poisoned").peers();
    match resolve_recipient(&peers, &prefix) {
        Ok(uid) => {
            let node = Arc::clone(node);
            participant.register_host_task(tokio::spawn(async move {
                // The CLI has no media UI — a sent file is always a generic attachment.
                match node
                    .send_file_dm(
                        &uid,
                        std::path::Path::new(&path),
                        mesh_talk_core::file::FileKind::File,
                    )
                    .await
                {
                    // The durable outbox can still be waiting for consent or a route.
                    Ok(_) => emit(&format!("file queued for {uid}")),
                    Err(e) => emit(&format!("file send failed: {e}")),
                }
            }));
        }
        Err(ResolveError::NotFound) => emit(&format!("no peer matches prefix '{prefix}'")),
        Err(ResolveError::Ambiguous(n)) => {
            emit(&format!("'{prefix}' matches {n} peers; be more specific"))
        }
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn relay_receives_signed_lan_peers_when_its_routed_port_differs() {
        use mesh_talk_core::identity::account::Account;

        let relay = DeviceIdentity::generate();
        let other = DeviceIdentity::generate();
        let account = Account::generate();
        let reserved = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let lan_port = reserved.local_addr().unwrap().port();
        drop(reserved);
        let routed = mesh_talk_core::node::discovery_socket(0).unwrap();
        let routed_port = routed.local_addr().unwrap().port();
        let roster = Arc::new(Mutex::new(Roster::default()));
        let relay_announce =
            Announce::new_post_office_with_account(&relay, &account, "relay", 47475);
        spawn_relay_lan_discovery(
            lan_port,
            routed_port,
            Arc::clone(&roster),
            mesh_talk_core::discovery::service::shared_announce(&relay_announce),
            relay.user_id(),
        )
        .unwrap();
        let other_announce =
            Announce::new_post_office_with_account(&other, &account, "other", 47476);
        let sender = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        sender
            .send_to(
                &mesh_talk_core::discovery::announce::encode(&other_announce),
                ("127.0.0.1", lan_port),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if roster.lock().unwrap().get(&other.user_id()).is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn federation_seed_requires_full_identity_and_routed_endpoint() {
        let parsed: super::FederationSeed = "edbbf0daac94d930e687ba86c20d3f06@100.82.240.19:47479"
            .parse()
            .unwrap();
        assert_eq!(parsed.id, "edbbf0daac94d930e687ba86c20d3f06");
        assert_eq!(parsed.discovery.to_string(), "100.82.240.19:47479");
        assert!(
            "edbb@100.82.240.19:47479"
                .parse::<super::FederationSeed>()
                .is_err()
        );
        assert!(
            "edbbf0daac94d930e687ba86c20d3f06@invalid"
                .parse::<super::FederationSeed>()
                .is_err()
        );
        let args = Args::try_parse_from([
            "mesh-talk-node",
            "--keystore",
            "relay.keystore",
            "--password",
            "pw",
            "--name",
            "relay",
            "--post-office",
            "--bridge",
            "--federation-peer",
            "edbbf0daac94d930e687ba86c20d3f06@100.82.240.19:47479",
            "--federation-peer",
            "edbbf0daac94d930e687ba86c20d3f06@192.168.3.72:47479",
        ])
        .unwrap();
        assert_eq!(args.federation_peers.len(), 2);
    }
    use super::*;
    use mesh_talk_core::identity::device::DeviceIdentity;
    use std::net::SocketAddr;
    use std::time::Instant;

    #[test]
    fn cli_accepts_exactly_one_password_source() {
        let base = [
            "mesh-talk-node",
            "--keystore",
            "node.keystore",
            "--name",
            "relay",
        ];
        assert!(Args::try_parse_from(base).is_err());
        assert!(
            Args::try_parse_from([
                "mesh-talk-node",
                "--keystore",
                "node.keystore",
                "--name",
                "relay",
                "--password-file",
                "secret.txt",
                "--post-office",
            ])
            .is_ok()
        );
        assert!(
            Args::try_parse_from([
                "mesh-talk-node",
                "--keystore",
                "node.keystore",
                "--name",
                "relay",
                "--password",
                "pw",
                "--password-file",
                "secret.txt",
            ])
            .is_err()
        );
    }

    #[test]
    fn cli_browser_gateway_requires_an_interactive_node() {
        let base = [
            "mesh-talk-node",
            "--keystore",
            "node.keystore",
            "--password",
            "pw",
            "--name",
            "node",
        ];
        let gateway = [
            "--pwa-port",
            "8877",
            "--pwa-url",
            "https://mesh.example.org",
        ];
        let drive = ["--drive-only", "drive.json"];
        assert!(Args::try_parse_from(base.into_iter().chain(drive)).is_ok());
        assert!(Args::try_parse_from(base.into_iter().chain(gateway)).is_ok());
        for role in [&drive[..], &["--post-office"][..]] {
            let error =
                Args::try_parse_from(base.into_iter().chain(gateway).chain(role.iter().copied()))
                    .expect_err("a headless service cannot start the interactive browser gateway");
            assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
        }
        let office = [
            "--post-office",
            "--drive-config",
            "drive.json",
            "--office-http-port",
            "8878",
            "--office-http-grants",
            "grants.json",
        ];
        assert!(Args::try_parse_from(base.into_iter().chain(office)).is_ok());
        for origin in ["https://app.test,https://preview.test", "https://app.test"] {
            let parsed = Args::try_parse_from(
                base.into_iter()
                    .chain(office)
                    .chain(["--pwa-origin", origin]),
            )
            .unwrap();
            assert!(parsed.pwa_origin.iter_origins().eq(origin.split(',')));
        }
        for origin in [
            "https://app.test,https://*.test",
            "https://app.test,https://app.test",
        ] {
            assert!(
                Args::try_parse_from(
                    base.into_iter()
                        .chain(office)
                        .chain(["--pwa-origin", origin])
                )
                .is_err()
            );
        }
    }

    #[test]
    fn cli_discovery_defaults_follow_service_role_and_allow_explicit_fixture_ports() {
        let base = [
            "mesh-talk-node",
            "--keystore",
            "node.keystore",
            "--password",
            "pw",
            "--name",
            "node",
        ];
        let pin = "0123456789abcdef0123456789abcdef";
        let target = format!("{pin}@47474");
        let observer = [
            "--observe-lan-relay",
            target.as_str(),
            "--discovery-port",
            "51000",
        ];
        let fixture = Args::try_parse_from(base.into_iter().chain(observer)).unwrap();
        assert_eq!(fixture.observe_lan_relay, Some((pin.to_owned(), 47474)));
        assert!(
            Args::try_parse_from(base.into_iter().chain(observer).chain(["--post-office"]))
                .is_err()
        );
        assert!(parse_observed_relay("abcd@47474").is_err());
        assert!(parse_observed_relay(&format!("{pin}@0")).is_err());
        let desktop = Args::try_parse_from(base).unwrap();
        assert_eq!(desktop.discovery_port, 47474);
        assert_eq!(desktop.lan_announce_port, None);
        let mut relay = Args::try_parse_from(base.into_iter().chain(["--post-office"])).unwrap();
        relay.apply_discovery_defaults();
        assert_eq!(relay.port, 47479);
        assert_eq!(relay.discovery_port, 47478);
        assert_eq!(relay.lan_announce_port, Some(47474));
        let isolated = Args::try_parse_from(base.into_iter().chain([
            "--post-office",
            "--port",
            "0",
            "--discovery-port",
            "51000",
            "--lan-announce-port",
            "51001",
        ]))
        .unwrap();
        assert_eq!(isolated.port, 0);
        assert_eq!(isolated.discovery_port, 51000);
        assert_eq!(isolated.lan_announce_port, Some(51001));
        let mut isolated = Args::try_parse_from(base.into_iter().chain([
            "--post-office",
            "--discovery-port",
            "51000",
        ]))
        .unwrap();
        isolated.apply_discovery_defaults();
        assert_eq!(isolated.lan_announce_port, None);
    }

    #[test]
    fn auxiliary_lan_announce_is_relay_only() {
        let base = [
            "mesh-talk-node",
            "--keystore",
            "node.keystore",
            "--password",
            "pw",
            "--name",
            "relay",
            "--lan-announce-port",
            "47474",
        ];
        assert!(Args::try_parse_from(base).is_err());
        assert_eq!(
            Args::try_parse_from(base.into_iter().chain(["--post-office"]))
                .unwrap()
                .lan_announce_port,
            Some(47474)
        );
    }

    #[test]
    fn preferred_relay_requires_discovery_and_tcp_proxy_flags_are_rejected() {
        let client = [
            "mesh-talk-node",
            "--keystore",
            "client.keystore",
            "--password",
            "pw",
            "--name",
            "client",
            "--bridge-hub-id",
            "0123456789abcdef0123456789abcdef",
        ];
        assert!(Args::try_parse_from(client).is_err());
        assert!(Args::try_parse_from(client.into_iter().chain(["--bridge-discovery"])).is_ok());
        let gateway = [
            "mesh-talk-node",
            "--keystore",
            "gateway.keystore",
            "--password",
            "pw",
            "--name",
            "gateway",
            "--post-office",
            "--bridge",
            "--bridge-peer",
            "127.0.0.1:47474",
            "--bridge-peer-id",
            "0123456789abcdef0123456789abcdef",
            "--bridge-proxy-port",
            "0",
        ];
        assert_eq!(
            Args::try_parse_from(gateway).unwrap_err().kind(),
            clap::error::ErrorKind::UnknownArgument
        );
    }

    #[test]
    fn origin_sharing_requires_explicit_opt_in_and_bridge_discovery() {
        let base = [
            "mesh-talk-node",
            "--keystore",
            "client.keystore",
            "--password",
            "pw",
            "--name",
            "client",
        ];
        assert!(!Args::try_parse_from(base).unwrap().share_discovery_origin);
        assert!(
            Args::try_parse_from(base.into_iter().chain(["--share-discovery-origin"])).is_err()
        );
        assert!(
            Args::try_parse_from(
                base.into_iter()
                    .chain(["--bridge-discovery", "--share-discovery-origin",])
            )
            .unwrap()
            .share_discovery_origin
        );
    }

    #[cfg(unix)]
    #[test]
    fn password_file_requires_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("password");
        std::fs::write(&path, b"private-value\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_password_file(&path).unwrap(), "private-value");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            read_password_file(&path).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&path, b"line one\nline two\n").unwrap();
        assert_eq!(
            read_password_file(&path).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn verified_peer_fingerprint_is_canonical_across_cli_restart() {
        let upper = "AB".repeat(16);
        let lower = "ab".repeat(16);
        assert_eq!(canonical_verified_peer(&upper), Some(lower.clone()));
        assert_eq!(canonical_verified_peer("not-a-device-id"), None);
        let dir = tempfile::tempdir().unwrap();
        let path = verified_peer_path(dir.path());
        std::fs::write(&path, format!("{upper}\ninvalid\n")).unwrap();
        assert_eq!(load_verified_peers(&path), BTreeSet::from([lower.clone()]));
        save_verified_peers(&path, &load_verified_peers(&path)).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), format!("{lower}\n"));
    }

    #[test]
    fn channel_replica_parser_accepts_only_a_prefix_and_on_or_off() {
        assert_eq!(parse_replica_command("abc on"), Some(("abc", true)));
        assert_eq!(parse_replica_command("abc off"), Some(("abc", false)));
        for input in ["", "abc", "abc maybe", "abc on extra"] {
            assert_eq!(parse_replica_command(input), None);
        }
    }

    #[test]
    fn account_message_parser_requires_a_full_account_and_preserves_text() {
        let account = "a".repeat(32);
        assert_eq!(
            parse_account_message(&format!("{account} hello  mesh")),
            Ok((account.as_str(), "hello  mesh"))
        );
        for input in [
            "",
            "alice hello",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz hi",
        ] {
            assert!(parse_account_message(input).is_err());
        }
    }

    #[tokio::test]
    async fn account_message_handler_reports_usage_and_unknown_accounts() {
        let root = tempfile::tempdir().unwrap();
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let discovery_port = socket.local_addr().unwrap().port();
        drop(socket);
        let runtime = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            "cli-test",
            "CLI test",
            "test-password",
            discovery_port,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        assert!(
            send_account_command(&runtime.handle(), "invalid")
                .await
                .unwrap_err()
                .contains("usage:")
        );
        assert!(
            send_account_command(&runtime.handle(), &format!("{} hello", "a".repeat(32)))
                .await
                .unwrap_err()
                .contains("unknown peer:")
        );
    }

    #[tokio::test]
    async fn account_message_handler_delivers_to_real_account_history() {
        let root = tempfile::tempdir().unwrap();
        let a_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let b_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let a_port = a_socket.local_addr().unwrap().port();
        let b_port = b_socket.local_addr().unwrap().port();
        drop((a_socket, b_socket));
        let sender = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            "sender",
            "Sender",
            "test-password",
            a_port,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let recipient = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            "recipient",
            "Recipient",
            "test-password",
            b_port,
            move |dm| {
                let _ = tx.send(dm);
            },
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        for (runtime, port) in [(&sender, b_port), (&recipient, a_port)] {
            let announcement = runtime
                .handle()
                .signed_announce(runtime.display_name(), runtime.listen_tcp_port());
            let bytes = mesh_talk_core::discovery::announce::encode(&announcement);
            std::net::UdpSocket::bind("127.0.0.1:0")
                .unwrap()
                .send_to(&bytes, (std::net::Ipv4Addr::LOCALHOST, port))
                .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(10), async {
            while sender.peer_public(recipient.user_id()).is_none()
                || recipient.peer_public(sender.user_id()).is_none()
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::timeout(
            Duration::from_secs(15),
            send_account_command(
                &sender.handle(),
                &format!("{} native account delivery", recipient.account_id()),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let received = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received.text, b"native account delivery");
        assert!(
            recipient
                .account_history(sender.account_id(), 20)
                .unwrap()
                .iter()
                .any(|entry| entry.text == b"native account delivery")
        );
    }

    fn peer(name: &str) -> PeerRecord {
        PeerRecord {
            public: DeviceIdentity::generate().public(),
            addr: "127.0.0.1:4000".parse::<SocketAddr>().unwrap(),
            routes: Vec::new(),
            name: name.to_string(),
            post_office: false,
            account_id: None,
            last_seen: Instant::now(),
        }
    }

    #[test]
    fn unique_prefix_resolves_to_the_full_user_id() {
        let p = peer("Alice");
        let full = p.public.user_id();
        let prefix = &full[..8];
        let peers = vec![p];
        assert_eq!(resolve_recipient(&peers, prefix), Ok(full));
    }

    #[test]
    fn no_match_is_not_found() {
        let peers = vec![peer("Alice")];
        // user_ids are lowercase hex; "zzzz" can never be a prefix.
        assert_eq!(
            resolve_recipient(&peers, "zzzz"),
            Err(ResolveError::NotFound)
        );
    }

    #[test]
    fn full_user_id_as_prefix_resolves() {
        // Users often paste a complete user_id; an exact match must still resolve.
        let p = peer("Alice");
        let full = p.public.user_id();
        let peers = vec![p];
        assert_eq!(resolve_recipient(&peers, &full), Ok(full));
    }

    #[test]
    fn ambiguous_prefix_reports_the_count() {
        let peers = vec![peer("Alice"), peer("Bob"), peer("Carol")];
        // The empty prefix matches every peer (random fingerprints share no
        // deterministic non-empty prefix, so "" is the portable way to force a
        // multi-way match); the REPL guards against an empty prefix separately.
        assert_eq!(
            resolve_recipient(&peers, ""),
            Err(ResolveError::Ambiguous(3))
        );
    }

    #[test]
    fn empty_roster_is_not_found() {
        assert_eq!(resolve_recipient(&[], "ab"), Err(ResolveError::NotFound));
    }
}
