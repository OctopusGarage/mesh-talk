//! Opt-in HTTP adapter over the existing indexed post-office storage owner.
#[path = "office_http/availability.rs"]
mod availability;
#[path = "office_http/live.rs"]
mod live;
#[path = "office_http/mobile.rs"]
mod mobile;
#[path = "office_http/public_presence.rs"]
mod public_presence;
#[path = "office_http/public_wake.rs"]
mod public_wake;
#[path = "office_http/push.rs"]
pub(super) mod push;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderValue, StatusCode},
    routing::post,
};
use bincode::Options;
use mesh_talk_core::browser_gateway::PwaOrigins;
use mesh_talk_core::{
    eventlog::{ConversationId, Event, LogError, sync::network::NetworkSyncStore},
    identity::device::DeviceIdentity,
    postoffice::{
        IndexedPostOffice,
        browser_mail_page::BrowserMailPage,
        federation::FederationDirectory,
        public_custody::{DepositChange, PublicCustody, routes::Access},
    },
};
use mesh_talk_protocol::mailbox::{
    browser::{
        challenge_attempt, challenge_lifetime_ms, challenge_window_ms, custody_text,
        directory_entry_allowed, directory_max_rows, office_request_text, verify_certificate,
    },
    watch::MailboxWatchToken,
};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Deserialize, Clone, Eq, Hash, PartialEq)]
struct Scope {
    account: String,
    device: String,
    mailbox: String,
}

impl Scope {
    fn matches_presence(&self, lease: &Scope, phone: Option<&str>) -> bool {
        self.account == lease.account
            && self.mailbox == lease.mailbox
            && phone.is_none_or(|expected| lease.device == expected)
    }
}

#[derive(Deserialize)]
struct Grant {
    #[serde(flatten)]
    scope: Scope,
    role: String,
    certificate: Option<String>,
    #[serde(default, rename = "acceptPaired")]
    accept_paired: bool,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Rule {
    Account(AccountRule),
    Scoped(Grant),
}
#[derive(Deserialize)]
#[serde(tag = "role", deny_unknown_fields)]
enum AccountRule {
    #[serde(rename = "account")]
    Allow { account: String },
    #[serde(rename = "account-bridge")]
    Bridge { account: String, device: String },
    #[serde(rename = "revocation-source")]
    Source {
        account: String,
        key: String,
        #[serde(default)]
        additional: Vec<String>,
    },
    #[serde(rename = "revoke-device")]
    Revoke { account: String, device: String },
}
#[derive(Default)]
struct Accounts {
    bridges: HashSet<([u8; 32], [u8; 32])>,
    sources: HashMap<[u8; 32], HashSet<[u8; 32]>>,
    denied: Mutex<HashSet<(String, String)>>,
    allowed: HashSet<[u8; 32]>,
    revoked: HashSet<([u8; 32], [u8; 32])>,
}
impl Accounts {
    fn insert(&mut self, rule: AccountRule) -> Result<(), Error> {
        match rule {
            AccountRule::Bridge { account, device } => {
                let pair = (decode(&account)?, decode(&device)?);
                if !self.bridges.contains(&pair)
                    && self.bridges.iter().filter(|(id, _)| id == &pair.0).count() >= 4
                {
                    return Err(StatusCode::BAD_REQUEST);
                }
                self.bridges.insert(pair);
            }
            AccountRule::Source {
                account,
                key,
                additional,
            } => {
                let id = decode(&account)?;
                if self.sources.contains_key(&id)
                    || additional.len() >= super::office_upstream::MAX_UPSTREAMS
                {
                    return Err(StatusCode::BAD_REQUEST);
                }
                let mut pins = HashSet::from([decode(&key)?]);
                for pin in additional {
                    if !pins.insert(decode(&pin)?) {
                        return Err(StatusCode::BAD_REQUEST);
                    }
                }
                self.sources.insert(id, pins);
            }
            AccountRule::Allow { account } => {
                self.allowed.insert(decode(&account)?);
            }
            AccountRule::Revoke { account, device } => {
                self.revoked.insert((decode(&account)?, decode(&device)?));
            }
        }
        Ok(())
    }
    fn revoked(&self, scope: &Scope) -> bool {
        let (Ok(account), Ok(device)) = (decode(&scope.account), decode(&scope.device)) else {
            return true;
        };
        self.revoked.contains(&(account, device))
            || self
                .denied
                .lock()
                .expect("device exclusions")
                .contains(&(scope.account.clone(), scope.device.clone()))
    }
    fn bridge(&self, scope: &Scope) -> bool {
        matches!((decode(&scope.account),decode(&scope.device)),(Ok(a),Ok(d)) if self.bridges.contains(&(a,d)))
    }
    fn admits(&self, scope: &Scope) -> bool {
        decode(&scope.account).is_ok_and(|account| self.allowed.contains(&account))
            && !self.revoked(scope)
    }
}
/// Restrict the proxy to explicitly listed, currently authorized accounts.
/// A LAN grant alone must never publish a mailbox or a bridge on the Internet.
#[derive(Clone)]
pub(super) struct ProxyAccess(Arc<HashSet<String>>);
impl ProxyAccess {
    pub(super) fn new(keys: Vec<String>) -> Option<Self> {
        if keys.is_empty()
            || keys.len() > 32
            || keys
                .iter()
                .any(|k| decode::<32>(k).is_err() || k.to_ascii_lowercase() != *k)
        {
            return None;
        }
        Some(Self(Arc::new(keys.into_iter().collect())))
    }

    fn check(&self, office: &Office, body: &Value) -> Result<(), Error> {
        let scope = request_scope(body)?;
        if !self.0.contains(&scope.account)
            || !office.accounts.admits(&scope)
            || office.bridge_allowed(&scope)
            || body.get("apply").is_some()
            || !valid_certificate(&scope, body["certificate"].as_str())
        {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(())
    }
}

fn local_directory_request(action: &str, body: &Value) -> bool {
    action == "directory"
        && body["packet"]
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .is_some_and(|v| v.get("gateways").is_some())
}

pub(super) struct Office {
    pub(super) lan_directory: std::sync::OnceLock<mesh_talk_core::node::LanOfficeDirectory>,
    exclusions: std::path::PathBuf,
    denial_change: tokio::sync::watch::Sender<()>,
    denial_writer: Mutex<()>,
    mobile: Option<mobile::Mobile>,
    push: std::sync::OnceLock<push::Provider>,
    accounts: Accounts,
    inbox: Option<super::office_lan::Inbox>,
    identity: DeviceIdentity,
    store: IndexedPostOffice,
    public_custody: Option<PublicCustody>,
    grants: HashSet<Scope>,
    devices: HashSet<Scope>,
    paired: HashMap<(String, String), Vec<Scope>>,
    revoked: HashSet<Scope>,
    directory: Option<FederationDirectory>,
    watch_capacity: tokio::sync::Semaphore,
    phone_capacity: Arc<tokio::sync::Semaphore>,
    watchers: HashMap<Scope, tokio::sync::Semaphore>,
    pub(super) turn: std::sync::OnceLock<Arc<mesh_talk_core::postoffice::TurnIssuer>>,
    live: live::Rendezvous,
    sessions: public_wake::Sessions,
    availability: Mutex<HashMap<(String, String), availability::Entry>>,
    leases: Mutex<HashMap<(String, String), public_presence::Packet>>,
    snapshots: Mutex<HashMap<Scope, (u64, String)>>,
    challenges: Mutex<Challenges>,
}

#[derive(Default)]
struct Challenges {
    pending: HashMap<String, (Scope, Instant)>,
    window: u64,
    attempts: HashMap<String, HashMap<String, u32>>,
    devices: usize,
}

impl Challenges {
    fn public_lifetime(&mut self, scope: &Scope, now_ms: u64) -> Result<Duration, Error> {
        let window = now_ms / u64::from(challenge_window_ms());
        if window != self.window {
            self.window = window;
            self.attempts.clear();
            self.devices = 0;
        }
        let account = self.attempts.get(&scope.account);
        let previous = account
            .and_then(|devices| devices.get(&scope.device))
            .copied()
            .unwrap_or(0);
        // Bound aggregate memory across all accounts served by this process.
        if previous == 0 && self.devices >= 4096 {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let next = challenge_attempt(account.map_or(0, |a| a.len() as u32), previous)
            .ok_or(StatusCode::TOO_MANY_REQUESTS)?;
        self.attempts
            .entry(scope.account.clone())
            .or_default()
            .insert(scope.device.clone(), next);
        self.devices += usize::from(previous == 0);
        let mut total = 0;
        let mut scoped = 0;
        for (other, _) in self.pending.values() {
            total += u32::from(other.account == scope.account);
            scoped += u32::from(other == scope);
        }
        challenge_lifetime_ms(total, scoped)
            .map(|ms| Duration::from_millis(ms.into()))
            .ok_or(StatusCode::TOO_MANY_REQUESTS)
    }
    fn consume(&mut self, nonce: &str, scope: &Scope) -> bool {
        if self
            .pending
            .get(nonce)
            .is_some_and(|(owner, expires)| owner == scope && *expires > Instant::now())
        {
            self.pending.remove(nonce);
            return true;
        }
        false
    }
}
#[derive(PartialEq)]
enum OfficeMailboxStamp {
    Lan(MailboxWatchToken),
    Public(Option<i64>),
}
type Error = StatusCode;
fn decode<const N: usize>(value: &str) -> Result<[u8; N], Error> {
    let mut out = [0; N];
    hex::decode_to_slice(value, &mut out).map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(out)
}
fn field<'a>(b: &'a Value, k: &str) -> Result<&'a str, Error> {
    b.get(k)
        .and_then(Value::as_str)
        .ok_or(StatusCode::BAD_REQUEST)
}
fn request_scope(body: &Value) -> Result<Scope, Error> {
    let account = field(body, "account")?;
    let device = field(body, "device")?;
    let mailbox = field(body, "mailbox")?;
    if [account, device, mailbox]
        .iter()
        .any(|key| key.bytes().any(|v| v.is_ascii_uppercase()))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    decode::<32>(account)?;
    decode::<32>(device)?;
    if !decode::<32>(mailbox)?.starts_with(b"MTF3") {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Scope {
        account: account.to_owned(),
        device: device.to_owned(),
        mailbox: mailbox.to_owned(),
    })
}

struct AccessRules {
    watchers: HashMap<Scope, tokio::sync::Semaphore>,
    accounts: Accounts,
    exclusions: std::path::PathBuf,
    allowed: HashSet<Scope>,
    devices: HashSet<Scope>,
    paired: HashMap<(String, String), Vec<Scope>>,
    revoked: HashSet<Scope>,
    imported: HashMap<[u8; 32], bool>,
}

fn load_access(
    store: &IndexedPostOffice,
    grants: &std::path::Path,
    origin: &str,
    inbox: Option<&super::office_lan::Inbox>,
    public_custody: Option<&PublicCustody>,
) -> std::io::Result<AccessRules> {
    let mut data = Vec::new();
    std::fs::File::open(grants)?
        .take(128 * 1024 + 1)
        .read_to_end(&mut data)?;
    let invalid = || std::io::Error::other("invalid post-office grants");
    if data.len() > 128 * 1024 {
        return Err(invalid());
    }
    let rows: Vec<Rule> = serde_json::from_slice(&data)?;
    if rows.len() > 256 {
        return Err(invalid());
    }
    let mut watchers = HashMap::new();
    let mut allowed = HashSet::new();
    let mut devices = HashSet::new();
    let mut paired = HashMap::<_, Vec<Scope>>::new();
    let mut revoked = HashSet::new();
    let mut accounts = Accounts::default();
    let mut imported = HashMap::new();
    for rule in rows {
        let grant = match rule {
            Rule::Account(rule) => {
                accounts.insert(rule).map_err(|_| invalid())?;
                continue;
            }
            Rule::Scoped(grant) => grant,
        };
        decode::<32>(&grant.scope.account).map_err(|_| invalid())?;
        decode::<32>(&grant.scope.device).map_err(|_| invalid())?;
        let mailbox = decode::<32>(&grant.scope.mailbox).map_err(|_| invalid())?;
        if !mailbox.starts_with(b"MTF3")
            || [
                &grant.scope.account,
                &grant.scope.device,
                &grant.scope.mailbox,
            ]
            .iter()
            .any(|key| key.bytes().any(|v| v.is_ascii_uppercase()))
        {
            return Err(invalid());
        }
        match grant.role.as_str() {
            "bridge" => {
                watchers.insert(grant.scope.clone(), tokio::sync::Semaphore::new(1));
                if grant.accept_paired {
                    paired
                        .entry((grant.scope.account.clone(), grant.scope.mailbox.clone()))
                        .or_default()
                        .push(grant.scope.clone());
                }
            }
            "revoked" => {
                revoked.insert(grant.scope);
                continue;
            }
            "device" => {
                devices.insert(grant.scope.clone());
                if !valid_certificate(&grant.scope, grant.certificate.as_deref()) {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
        allowed.insert(grant.scope);
    }
    // A stopped import is the initial grant owner for its account. Operators
    // can add denials but must not accidentally widen access via another file.
    for (account, policy) in store.restored_authorities(origin).map_err(|_| invalid())? {
        let account_hex = hex::encode(account);
        if public_custody.is_none()
            || inbox.is_some()
            || accounts.allowed.contains(&account)
            || accounts.bridges.iter().any(|(a, _)| a == &account)
            || allowed.iter().any(|scope| scope.account == account_hex)
        {
            return Err(invalid());
        }
        imported.insert(account, policy.disabled);
        if policy.disabled {
            // The imported policy reserves this account. No local rule may
            // reopen it, including the separate signed denial endpoint.
            accounts.sources.remove(&account);
            continue;
        }
        accounts.bridges.extend(
            policy
                .account_bridges
                .into_iter()
                .map(|device| (account, device)),
        );
        if policy.account_access {
            accounts.allowed.insert(account);
        }
        accounts
            .revoked
            .extend(policy.revoked.into_iter().map(|d| (account, d)));
        let scope = |(device, mailbox): ([u8; 32], [u8; 32])| Scope {
            account: account_hex.clone(),
            device: hex::encode(device),
            mailbox: hex::encode(mailbox),
        };
        for grant in policy.grants.into_iter().map(scope) {
            devices.insert(grant.clone());
            allowed.insert(grant);
        }
        for bridge in policy.bridges.into_iter().map(scope) {
            watchers.insert(bridge.clone(), tokio::sync::Semaphore::new(1));
            allowed.insert(bridge);
        }
        for bridge in policy.paired_access.into_iter().map(scope) {
            paired
                .entry((account_hex.clone(), bridge.mailbox.clone()))
                .or_default()
                .push(bridge);
        }
    }
    if let Some(lan) = inbox {
        for device in &devices {
            let public = decode(&device.account).map_err(|_| invalid())?;
            if lan.trusts(public) && !accounts.revoked(device) && !revoked.contains(device) {
                accounts.allowed.insert(public);
            }
        }
    }
    let exclusions = grants.with_extension("denials");
    if let Some(public) = public_custody {
        accounts
            .revoked
            .extend(public.device_denials().map_err(|_| invalid())?);
    } else if !accounts.sources.is_empty() {
        std::fs::create_dir_all(&exclusions)?;
        for entry in std::fs::read_dir(&exclusions)? {
            let name = entry?.file_name();
            let Some((a, d)) = name.to_str().and_then(|n| n.split_once('.')) else {
                continue;
            };
            if decode::<32>(a).is_ok() && decode::<32>(d).is_ok() {
                accounts.revoked.insert((
                    decode(a).map_err(|_| invalid())?,
                    decode(d).map_err(|_| invalid())?,
                ));
            }
        }
    }
    Ok(AccessRules {
        watchers,
        accounts,
        exclusions,
        allowed,
        devices,
        paired,
        revoked,
        imported,
    })
}

pub(super) fn export_authority(
    store: &IndexedPostOffice,
    grants: &std::path::Path,
    origin: &str,
    account: [u8; 32],
) -> std::io::Result<mesh_talk_core::postoffice::public_custody::restore::Authority> {
    use mesh_talk_core::postoffice::public_custody::restore::Authority;
    let invalid = || std::io::Error::other("unrepresentable or unknown account policy");
    let rules = load_access(
        store,
        grants,
        origin,
        None,
        Some(store.existing_public_custody().ok_or_else(invalid)?),
    )?;
    let name = hex::encode(account);
    // The portable table can express only account-wide device denials.
    if rules.revoked.iter().any(|s| s.account == name) {
        return Err(invalid());
    }
    if rules.imported.get(&account) == Some(&true) {
        return Ok(Authority {
            disabled: true,
            ..Default::default()
        });
    }
    let mut policy = Authority {
        account_access: rules.accounts.allowed.contains(&account),
        ..Default::default()
    };
    for &(a, d) in &rules.accounts.revoked {
        if a == account {
            policy.revoked.push(d);
        }
    }
    for &(a, d) in &rules.accounts.bridges {
        if a == account && !policy.revoked.contains(&d) {
            policy.account_bridges.push(d);
        }
    }
    for scope in rules.allowed.iter().filter(|s| s.account == name) {
        if rules.accounts.revoked(scope) {
            continue;
        }
        let pair = (
            decode(&scope.device).map_err(|_| invalid())?,
            decode(&scope.mailbox).map_err(|_| invalid())?,
        );
        if rules.watchers.contains_key(scope) {
            if rules.devices.contains(scope) {
                return Err(invalid());
            }
            policy.bridges.push(pair);
            if rules
                .paired
                .get(&(name.clone(), scope.mailbox.clone()))
                .is_some_and(|list| list.contains(scope))
            {
                policy.paired_access.push(pair);
            }
        } else {
            policy.grants.push(pair);
        }
    }
    if !rules.imported.contains_key(&account)
        && !policy.account_access
        && policy.account_bridges.is_empty()
        && policy.grants.is_empty()
        && policy.bridges.is_empty()
        && policy.revoked.is_empty()
    {
        return Err(invalid());
    }
    Ok(policy)
}

pub(super) fn router(
    store: IndexedPostOffice,
    identity: DeviceIdentity,
    grants: &std::path::Path,
    directory: Option<FederationDirectory>,
    origins: PwaOrigins,
    inbox: Option<super::office_lan::Inbox>,
    public_custody: Option<PublicCustody>,
) -> std::io::Result<(Router, Arc<Office>)> {
    // A single-origin snapshot must not silently widen its restored grants.
    let origin = origins.iter_origins().collect::<Vec<_>>().join(",");
    let AccessRules {
        watchers,
        accounts,
        exclusions,
        allowed,
        devices,
        paired,
        revoked,
        ..
    } = load_access(
        &store,
        grants,
        &origin,
        inbox.as_ref(),
        public_custody.as_ref(),
    )?;
    let office = Arc::new(Office {
        lan_directory: Default::default(),
        inbox,
        identity,
        store,
        public_custody,
        watch_capacity: tokio::sync::Semaphore::new(4),
        phone_capacity: Arc::new(tokio::sync::Semaphore::new(4)),
        watchers,
        accounts,
        exclusions,
        denial_writer: Mutex::new(()),
        push: Default::default(),
        mobile: mobile::Mobile::new(&origins),
        denial_change: tokio::sync::watch::channel(()).0,
        grants: allowed,
        devices,
        paired,
        revoked,
        directory,
        turn: Default::default(),
        live: Default::default(),
        sessions: Default::default(),
        availability: Mutex::default(),
        leases: Mutex::default(),
        snapshots: Mutex::default(),
        challenges: Mutex::default(),
    });
    let router = Router::new()
        .route("/v1/{action}", post(http_response))
        .route("/v1/wake", axum::routing::get(public_wake::wake))
        .route("/v1/events", axum::routing::get(events::<false>))
        .route("/v1/device-events", axum::routing::get(events::<true>))
        .layer(DefaultBodyLimit::max(128 * 1024))
        .with_state(office.clone());
    Ok((origins.protect(router), office))
}
// The signed watch set carries only the opaque suffixes of MTF3 IDs.
// Reads, writes and calls retain their independent authorization.
fn inbox_scopes(packet: &str, primary: &Scope) -> Result<Vec<ConversationId>, Error> {
    use base64::Engine;
    let encoded = packet
        .strip_prefix("inbox-v1/")
        .ok_or(StatusCode::BAD_REQUEST)?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    decode_inbox(&raw, primary, 63)
}

fn decode_inbox(raw: &[u8], primary: &Scope, limit: usize) -> Result<Vec<ConversationId>, Error> {
    let (suffixes, remainder) = raw.as_chunks::<28>();
    if suffixes.len() > limit || !remainder.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut extra = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for suffix in suffixes {
        let mut id = [0; 32];
        id[..4].copy_from_slice(b"MTF3");
        id[4..].copy_from_slice(suffix);
        let conversation = ConversationId::new(id);
        if hex::encode(id) == primary.mailbox || !seen.insert(conversation) || *suffix == [0; 28] {
            return Err(StatusCode::BAD_REQUEST);
        }
        extra.push(conversation);
    }
    Ok(extra)
}

async fn events<const DESKTOP: bool>(
    State(office): State<Arc<Office>>,
    origin: Option<axum::Extension<HeaderValue>>,
    proxy: Option<axum::Extension<ProxyAccess>>,
    lifetime: Option<axum::Extension<mesh_talk_core::lan_https::SocketLifetime>>,
    headers: axum::http::HeaderMap,
    ws: axum::extract::ws::WebSocketUpgrade,
) -> Result<axum::response::Response, Error> {
    use mesh_talk_core::browser_gateway::{protocol_proof, serve_session};
    let protocol = "mt-mail-v2";
    let mut proof: Value = if DESKTOP {
        mesh_talk_core::browser_gateway::native_protocol_proof(&headers, protocol)?
    } else {
        protocol_proof(&headers, &origin.ok_or(StatusCode::FORBIDDEN)?.0, protocol)?
    };
    if let Some(gate) = &proxy {
        gate.check(&office, &proof)?;
    }
    let primary = request_scope(&proof)?;
    let more = proof
        .as_object_mut()
        .and_then(|obj| obj.remove("also"))
        .unwrap_or(json!([]));
    let extra = more
        .as_array()
        .filter(|rows| rows.len() <= 2)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let mut scopes = Vec::new();
    for item in std::iter::once(&proof).chain(extra) {
        let scope = request_scope(item)?;
        let conversation = ConversationId::new(decode::<32>(&scope.mailbox)?);
        if (DESKTOP && !valid_certificate(&scope, item["certificate"].as_str()))
            || scope.device != primary.device
            || scope.account != primary.account
            || scopes.contains(&conversation)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let _ = handler(
            State(office.clone()),
            Path("events".into()),
            None,
            Json(item.clone()),
        )
        .await?;
        scopes.push(conversation);
    }
    let permit = office
        .phone_capacity
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let permitted = scopes.clone();
    let packet = field(&proof, "packet")?;
    let deferred = packet
        .strip_prefix("inbox-v2/")
        .map(decode::<32>)
        .transpose()?;
    if deferred.is_some() && (DESKTOP || !extra.is_empty()) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if packet.starts_with("inbox-v1/") {
        if DESKTOP || !extra.is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        scopes.extend(inbox_scopes(packet, &primary)?.into_iter().filter(|id| {
            let scope = Scope {
                mailbox: hex::encode(id.as_bytes()),
                ..primary.clone()
            };
            office.phone_allowed(&scope) && !office.bridge_allowed(&scope)
        }));
    }
    let mut changes = office.subscribe_mail_changes();
    let mut denied = office.denial_change.subscribe();
    if scopes.iter().any(|id| {
        !office.phone_allowed(&Scope {
            mailbox: hex::encode(id.as_bytes()),
            ..primary.clone()
        })
    }) {
        return Err(StatusCode::FORBIDDEN);
    }
    let session = office.clone();
    let account = decode::<32>(&primary.account)?;
    Ok(ws
        .protocols([protocol])
        .max_frame_size(128 * 1024)
        .max_message_size(128 * 1024)
        .on_upgrade(move |mut socket| async move {
            let _permit = permit;
            if let Some(expected) = deferred {
                use axum::extract::ws::Message;
                let Ok(Some(Ok(Message::Binary(raw)))) = tokio::time::timeout(Duration::from_secs(5), socket.recv()).await else {return};
                if <[u8;32]>::from(Sha256::digest(&raw)) != expected {return}
                let Ok(extra) = decode_inbox(&raw, &primary, 2048) else {return};
                scopes.extend(extra.into_iter().filter(|id| {
                    let scope = Scope { mailbox: hex::encode(id.as_bytes()), ..primary.clone() };
                    office.phone_allowed(&scope) && !office.bridge_allowed(&scope)
                }));
            }
            let watched = Arc::new(scopes);
            let snapshot = || {
                let office = office.clone();
                let scopes = watched.clone();
                tokio::task::spawn_blocking(move || {
                    let mut stamps = Vec::with_capacity(scopes.len());
                    for page in scopes.chunks(64) {
                        stamps.extend(office.watch_snapshot(&account, page)?);
                    }
                    Ok::<_,LogError>(stamps)
                })
            };
            let Ok(Ok(mut last)) = snapshot().await else {return};
            if denied.has_changed().unwrap_or(true) {return}
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            let live = tx.clone();
            let permitted_count = permitted.len();
            let publish = async {
                for (id,stamp) in watched.iter().zip(&last).skip(permitted_count) {
                    let retained = match stamp {
                        OfficeMailboxStamp::Lan(token) => token.first_seen.is_some(),
                        OfficeMailboxStamp::Public(cursor) => cursor.is_some(),
                    };
                    if retained && tx.send(format!("inbox/{}",hex::encode(id.as_bytes()))).await.is_err() {
                        return;
                    }
                }
                while changes.changed().await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    changes.borrow_and_update();
                    let Ok(Ok(now)) = snapshot().await else { break };
                    for (i, (before, after)) in last.iter().zip(&now).enumerate() {
                        if before != after
                            && tx
                                .send(if i >= permitted_count {
                                    format!("inbox/{}",hex::encode(watched[i].as_bytes()))
                                } else { ["changed", "changed/1", "changed/2"][i].to_owned() })
                                .await
                                .is_err()
                        {
                            return;
                        }
                    }
                    last = now;
                }
            };
            let exchange = |message| {
                mail_frame(&session, &primary, &permitted, Some(live.clone()), message,proxy.is_some())
            };
            let topology = async {
                if proxy.is_none() && !DESKTOP && office.accounts.admits(&primary)
                    && let Some(directory) = office.lan_directory.get() {
                    directory.notify(&tx).await;
                }
                std::future::pending::<()>().await;
            };
            tokio::select! {_=denied.changed()=>{},_=publish=>{},_=topology=>{},_=serve_session(socket,lifetime,rx,exchange)=>{}}
            session.live.retire(&live);
        }))
}

/// Socket membership narrows scope. The HTTP owner still verifies every
/// signature, current grant and nonce before accessing the shared mailbox.
async fn mail_frame(
    office: &Arc<Office>,
    primary: &Scope,
    permitted: &[ConversationId],
    live: Option<tokio::sync::mpsc::Sender<String>>,
    message: String,
    proxied: bool,
) -> Option<String> {
    #[derive(Deserialize)]
    struct Request {
        action: String,
        id: u64,
        body: Value,
    }
    let Request { action, id, body } = serde_json::from_str(&message).ok()?;
    if proxied && local_directory_request(&action, &body) {
        return None;
    }
    let scope = request_scope(&body).ok()?;
    let inventory = permitted.is_empty() && public_wake::control(primary);
    let phone = live.is_some() && !office.bridge_allowed(&scope) && office.phone_allowed(&scope);
    let client = if action == "challenge" && phone {
        let client = field(&body, "client").ok()?;
        decode::<32>(client).ok()?;
        if body.get("apply").is_some() {
            return None;
        }
        Some(client.to_owned())
    } else {
        None
    };
    let allowed = if inventory && public_wake::control(&scope) {
        action == "presence-bridge" && body["packet"] == r#"{"discover":true}"#
    } else {
        (matches!(action.as_str(), "read" | "deposit")
            || client.is_some()
            || (phone
                && (action != "live" || office.public_custody.is_some())
                && mesh_talk_protocol::mailbox::browser::phone_socket_action(&action)))
            && (inventory || permitted.contains(&ConversationId::new(decode(&scope.mailbox).ok()?)))
    };
    if !(1..=9_007_199_254_740_991).contains(&id)
        || !allowed
        || scope.account != primary.account
        || scope.device != primary.device
    {
        return None;
    }
    let (status, value) = match handle(office.clone(), action, body, live, None).await {
        Ok(Json(mut value)) => {
            if let Some(client) = client {
                value["signature"] = json!(identity_signature(office, &client));
            }
            (200, value)
        }
        Err(status) => (status.as_u16(), json!({})),
    };
    Some(json!({"id":id,"status":status,"value":value}).to_string())
}

fn identity_signature(office: &Office, client: &str) -> String {
    hex::encode(
        office
            .identity
            .sign(format!("mesh-talk-public-office-identity-v1\n{client}").as_bytes()),
    )
}

async fn handler(
    State(office): State<Arc<Office>>,
    Path(action): Path<String>,
    origin: Option<axum::Extension<HeaderValue>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, Error> {
    handle(office, action, body, None, origin.map(|v| v.0)).await
}

async fn http_response(
    office: State<Arc<Office>>,
    action: Path<String>,
    origin: Option<axum::Extension<HeaderValue>>,
    proxy: Option<axum::Extension<ProxyAccess>>,
    body: Json<Value>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Some(gate) = proxy
        && action.0 != "identity"
        && (!matches!(
            action.0.as_str(),
            "challenge" | "deposit" | "read" | "watch" | "directory" | "presence"
        ) || local_directory_request(&action.0, &body)
            || gate.check(&office, &body).is_err())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let challenge = action.0 == "challenge";
    let mut response = handler(office, action, origin, body).await.into_response();
    if challenge && response.status() == StatusCode::TOO_MANY_REQUESTS {
        response.headers_mut().insert(
            axum::http::header::RETRY_AFTER,
            HeaderValue::from_static("5"),
        );
    }
    response
}

async fn handle(
    office: Arc<Office>,
    action: String,
    body: Value,
    live: Option<tokio::sync::mpsc::Sender<String>>,
    origin: Option<HeaderValue>,
) -> Result<Json<Value>, Error> {
    if action == "identity" {
        let client = field(&body, "client")?;
        decode::<32>(client)?;
        return Ok(Json(
            json!({"signature":identity_signature(&office,client), "publicKey":hex::encode(office.identity.public().ed25519_pub),"accountAccess":!office.accounts.allowed.is_empty()}),
        ));
    }
    if action == "deny" {
        let account = field(&body, "account")?;
        let device = field(&body, "device")?;
        let signature = field(&body, "signature")?;
        let (account, device, signature) =
            (account.to_owned(), device.to_owned(), signature.to_owned());
        return tokio::task::spawn_blocking(move || {
            office.record_denial(&account, &device, &signature, None)?;
            Ok(Json(json!({"denied":true})))
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    let scope = request_scope(&body)?;
    // Requests for access use their own signed action. Even a valid application
    // nonce can never authorize reads, deposits or presence without a grant.
    let applying = action == "apply" || (action == "challenge" && body["apply"] == true);
    if office.revoked.contains(&scope) || office.accounts.revoked(&scope) {
        return Err(StatusCode::FORBIDDEN);
    }
    let certificate = body["certificate"].as_str();
    if applying {
        let account = decode::<32>(&scope.account)?;
        if !office
            .inbox
            .as_ref()
            .is_some_and(|inbox| inbox.accepts(account))
            || !valid_certificate(&scope, certificate)
        {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let bridge = office.accounts.bridge(&scope);
    let control = office.public_custody.is_some() && public_wake::control(&scope);
    if control && (!bridge || !matches!(action.as_str(), "challenge" | "presence-bridge")) {
        return Err(StatusCode::FORBIDDEN);
    }
    let explicit = bridge || office.grants.contains(&scope);
    let account_access = office.accounts.admits(&scope);
    if !applying
        && !explicit
        && (!office.paired_mailbox(&scope) || !valid_certificate(&scope, certificate))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if action == "challenge" {
        use mesh_talk_protocol::mailbox::browser::{public_phone_writer, public_writer};
        let phone = !applying
            && public_phone_writer(public_writer(
                bridge,
                explicit && !office.devices.contains(&scope),
                account_access,
            ));
        let account_access = account_access && phone;
        let live = u8::from(office.public_custody.is_some() && phone);
        let mut nonces = office.challenges.lock().expect("mailbox challenge");
        let now = Instant::now();
        nonces.pending.retain(|_, (_, expires)| *expires > now);
        if nonces.pending.len() >= 256 {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let lifetime = if office.public_custody.is_some() {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            nonces.public_lifetime(&scope, now_ms)?
        } else {
            if nonces.pending.values().filter(|(s, _)| s == &scope).count() >= 16 {
                return Err(StatusCode::TOO_MANY_REQUESTS);
            }
            Duration::from_secs(30)
        };
        let mut random = [0u8; 32];
        OsRng.fill_bytes(&mut random);
        let nonce = hex::encode(random);
        nonces
            .pending
            .insert(nonce.clone(), (scope, now + lifetime));
        return Ok(Json(
            json!({"nonce":nonce,"watch":1,"events":1,"multi":1,"inbox":if account_access {2} else {0},"inboxFrame":account_access,"directory":1,"availability":u8::from(account_access),"participant":u8::from(account_access),"contactNotes":u8::from(account_access),"phoneSocket":u8::from(phone),"socketProof":u8::from(phone),"live":live,"accountAccess":account_access}),
        ));
    }
    let wire = match action.as_str() {
        "deposit" => {
            Some(hex::decode(field(&body, "event")?).map_err(|_| StatusCode::BAD_REQUEST)?)
        }
        "mobile" if office.public_custody.is_some() && !bridge => None,
        "live" if live.is_some() => None,
        "read" | "watch" | "events" | "directory" | "presence" | "presence-bridge" | "apply" => {
            None
        }
        _ => return Err(StatusCode::NOT_FOUND),
    };
    let after = if matches!(action.as_str(), "read" | "watch") {
        body["after"]
            .as_i64()
            .filter(|a| *a >= 0)
            .ok_or(StatusCode::BAD_REQUEST)?
    } else {
        0
    };
    let with_expiry = body.get("lifetime").is_some();
    if with_expiry && (action != "read" || body["lifetime"] != 1 || !office.bridge_allowed(&scope))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let deadline = if action == "deposit" && body.get("expires").is_some() {
        if !office.bridge_allowed(&scope) {
            return Err(StatusCode::FORBIDDEN);
        }
        Some(
            body["expires"]
                .as_i64()
                .filter(|v| (1..=9_007_199_254_740_991).contains(v))
                .ok_or(StatusCode::BAD_REQUEST)?,
        )
    } else {
        None
    };
    let payload = if matches!(
        action.as_str(),
        "presence" | "presence-bridge" | "directory" | "events" | "live" | "mobile"
    ) {
        hex::encode(Sha256::digest(field(&body, "packet")?.as_bytes()))
    } else if action == "read" {
        if body.get("batch").is_some() || after > 9_007_199_254_740_991 {
            return Err(StatusCode::BAD_REQUEST);
        }
        if with_expiry {
            format!("page-v2:{after}")
        } else {
            format!("page-v1:{after}")
        }
    } else {
        wire.as_ref()
            .map_or_else(|| after.to_string(), |w| hex::encode(Sha256::digest(w)))
    };
    let payload = match deadline {
        Some(end) => format!("until-v1:{end}:{payload}"),
        None => payload,
    };
    let nonce = field(&body, "nonce")?;
    let sig = decode::<64>(field(&body, "signature")?)?;
    let signed = office_request_text(
        &action,
        &scope.account,
        &scope.device,
        &scope.mailbox,
        nonce,
        &payload,
    );
    if !DeviceIdentity::verify(&decode::<32>(&scope.device)?, signed.as_bytes(), &sig) {
        return Err(StatusCode::FORBIDDEN);
    }
    if !office
        .challenges
        .lock()
        .expect("mailbox challenge")
        .consume(nonce, &scope)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if action == "mobile" {
        return tokio::task::spawn_blocking(move || {
            office.mobile_request(&scope, field(&body, "packet")?, origin.as_ref())
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    if action == "live" {
        let sender = live.ok_or(StatusCode::FORBIDDEN)?;
        return tokio::task::spawn_blocking(move || office.forward_live(scope, body, sender))
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    if applying {
        let request = json!([{"role":"device","account":scope.account,"device":scope.device,"mailbox":scope.mailbox,"certificate":certificate}]);
        return tokio::task::spawn_blocking(move || {
            let inbox = office.inbox.as_ref().ok_or(StatusCode::FORBIDDEN)?;
            inbox
                .submit(request.to_string().as_bytes())
                .map_err(|err| match err.kind() {
                    std::io::ErrorKind::AlreadyExists => StatusCode::CONFLICT,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                })?;
            Ok(Json(json!({"pending":true})))
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    if action == "presence-bridge"
        && office.public_custody.is_some()
        && field(&body, "packet")? == r#"{"subscribe":true}"#
    {
        return if office.bridge_allowed(&scope) {
            Ok(Json(Value::Null))
        } else {
            Err(StatusCode::FORBIDDEN)
        };
    }
    if control {
        if field(&body, "packet")? != r#"{"discover":true}"# {
            return Err(StatusCode::FORBIDDEN);
        }
        return tokio::task::spawn_blocking(move || office.inventory(&scope))
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    if action == "presence-bridge" || (action == "presence" && office.public_custody.is_some()) {
        return tokio::task::spawn_blocking(move || {
            office.public_presence(&scope, field(&body, "packet")?, action == "presence-bridge")
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    if bridge && !matches!(action.as_str(), "watch" | "read" | "deposit" | "presence") {
        return Err(StatusCode::FORBIDDEN);
    }
    if action == "events" {
        let packet = field(&body, "packet")?;
        let inbox = (packet.starts_with("inbox-v1/") || packet.starts_with("inbox-v2/"))
            && account_access
            && valid_certificate(&scope, certificate);
        if (!inbox && packet != r#"{"subscribe":true}"#)
            || (office.grants.contains(&scope) && !office.devices.contains(&scope))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        return Ok(Json(Value::Null));
    }
    if action == "directory" {
        if office.grants.contains(&scope) && !office.devices.contains(&scope) {
            return Err(StatusCode::FORBIDDEN);
        }
        let packet: Value =
            serde_json::from_str(field(&body, "packet")?).map_err(|_| StatusCode::BAD_REQUEST)?;
        if packet["availability"] == 1 || packet["availability"] == 2 {
            if !account_access
                || !valid_certificate(&scope, certificate)
                || field(&body, "packet")?.len() > 24 * 1024
            {
                return Err(StatusCode::FORBIDDEN);
            }
            return tokio::task::spawn_blocking(move || {
                office.exchange_availability(scope, packet)
            })
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        }
        if let Some(challenge) = packet.get("gateways") {
            let challenge = challenge.as_str().ok_or(StatusCode::BAD_REQUEST)?;
            decode::<32>(challenge)?;
            let directory = office.lan_directory.get().ok_or(StatusCode::NOT_FOUND)?;
            if !account_access
                || !valid_certificate(&scope, certificate)
                || !office.phone_allowed(&scope)
            {
                return Err(StatusCode::FORBIDDEN);
            }
            let rows = directory
                .listeners(&office.identity)
                .await
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
            let _writer = office.denial_writer.lock().expect("denial writer");
            if !office.phone_allowed(&scope) {
                return Err(StatusCode::FORBIDDEN);
            }
            let proof = json!(["mesh-talk-lan-directory-v1", challenge, rows]);
            return Ok(Json(
                json!({"offices":rows,"signature":hex::encode(office.identity.sign(proof.to_string().as_bytes()))}),
            ));
        }
        let revision = packet["revision"].as_u64().ok_or(StatusCode::BAD_REQUEST)?;
        let data = match packet.get("data") {
            Some(Value::String(value)) => Some(value.clone()),
            Some(_) => return Err(StatusCode::BAD_REQUEST),
            None => None,
        };
        if !directory_entry_allowed(revision, data.as_ref().map(|v| v.len() as u32)) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let notes = if let Some(raw) = packet.get("notes") {
            if !account_access || !valid_certificate(&scope, certificate) {
                return Err(StatusCode::FORBIDDEN);
            }
            Some(
                serde_json::from_value::<[String; 2]>(raw.clone())
                    .map_err(|_| StatusCode::BAD_REQUEST)?,
            )
        } else {
            None
        };
        return tokio::task::spawn_blocking(move || {
            office.exchange_directory(scope, revision, data, notes)
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    if action == "presence" {
        return tokio::task::spawn_blocking(move || {
            let _authority = office.denial_writer.lock().expect("denial writer");
            office.presence(&scope, field(&body, "packet")?, None)
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    if action == "watch" {
        // Authenticated phones share a separate budget. Preserve four bridge
        // slots and at least eight short connections even under phone load.
        let watcher = office.watchers.get(&scope);
        let _permit = watcher
            .map(|s| s.try_acquire())
            .transpose()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
        let capacity = if bridge || watcher.is_some() {
            &office.watch_capacity
        } else {
            &office.phone_capacity
        };
        let _capacity = capacity
            .try_acquire()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
        // Subscribe before the indexed read so a commit cannot fall in the gap.
        // An unrelated change never discloses another mailbox's activity.
        let mut changes = office.subscribe_mail_changes();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let source = office.clone();
            let query = scope.clone();
            let page = tokio::task::spawn_blocking(move || {
                source.exchange(query, None, after, false, None)
            })
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
            if office.accounts.revoked(&scope) {
                return Err(StatusCode::FORBIDDEN);
            }
            if page.0["items"][0].is_object() {
                return Ok(page);
            }
            if !matches!(
                tokio::time::timeout_at(deadline, changes.changed()).await,
                Ok(Ok(()))
            ) {
                return Ok(page);
            }
            // Coalesce busy relay commits before rechecking this scope.
            tokio::time::sleep(Duration::from_millis(200)).await;
            changes.borrow_and_update();
        }
    }
    tokio::task::spawn_blocking(move || office.exchange(scope, wire, after, with_expiry, deadline))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lease {
    account: String,
    mailbox: String,
    device: String,
    target: String,
    expires: u64,
    announce: mesh_talk_core::discovery::Announce,
}

fn valid_certificate(scope: &Scope, certificate: Option<&str>) -> bool {
    let (Ok(account), Ok(device), Ok(signature)) = (
        decode::<32>(&scope.account),
        decode::<32>(&scope.device),
        decode::<64>(certificate.unwrap_or_default()),
    ) else {
        return false;
    };
    verify_certificate(&account, &device, &signature)
}
impl Office {
    fn exchange_directory(
        &self,
        mut scope: Scope,
        revision: u64,
        data: Option<String>,
        notes: Option<[String; 2]>,
    ) -> Result<Json<Value>, Error> {
        // A challenge issued before denial cannot commit or disclose a list after it.
        let _writer = self.denial_writer.lock().expect("denial writer");
        if !self.phone_allowed(&scope) {
            return Err(StatusCode::FORBIDDEN);
        }
        if let Some([permit, proof]) = notes {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let writer = mesh_talk_protocol::mailbox::browser::notes::notes_writer(
                now,
                &scope.account,
                &scope.device,
                &scope.mailbox,
                data.is_some(),
                &permit,
                &proof,
            )
            .ok_or(StatusCode::FORBIDDEN)?;
            for actor in [
                permit.split('\n').nth(5).ok_or(StatusCode::FORBIDDEN)?,
                writer.as_str(),
            ] {
                scope.device = actor.into();
                if !self.accounts.admits(&scope)
                    || self.accounts.bridge(&scope)
                    || !self.phone_allowed(&scope)
                {
                    return Err(StatusCode::FORBIDDEN);
                }
            }
        }
        let (version, contents) = if let Some(public) = &self.public_custody {
            public
                .directory_exchange(
                    &decode(&scope.account)?,
                    &decode(&scope.device)?,
                    &decode(&scope.mailbox)?,
                    revision,
                    data.as_deref(),
                )
                .map_err(public_rejection)?
        } else {
            let mut snapshots = self.snapshots.lock().expect("phone snapshot");
            if let Some(data) = data {
                if snapshots.len() >= directory_max_rows() as usize
                    && !snapshots.contains_key(&scope)
                {
                    return Err(StatusCode::INSUFFICIENT_STORAGE);
                }
                if snapshots.get(&scope).is_none_or(|v| v.0 < revision) {
                    snapshots.insert(scope.clone(), (revision, data));
                }
            }
            snapshots
                .get(&scope)
                .map(|(version, data)| (*version, (*version > revision).then(|| data.clone())))
                .unwrap_or_default()
        };
        Ok(Json(if version == 0 {
            json!({"revision":0})
        } else {
            json!({"revision":version,"data":contents})
        }))
    }

    fn paired_mailbox(&self, scope: &Scope) -> bool {
        (self.accounts.admits(scope)
            || self
                .paired
                .get(&(scope.account.clone(), scope.mailbox.clone()))
                .is_some_and(|bridges| bridges.iter().any(|bridge| self.bridge_allowed(bridge))))
            && !self.revoked.contains(scope)
    }
    pub(super) fn federation_directory(&self) -> Option<FederationDirectory> {
        self.directory.clone()
    }

    pub(super) fn upstream_account_allowed(&self, account: &[u8; 32], issuer: &[u8; 32]) -> bool {
        let device = self.identity.public().ed25519_pub;
        self.public_custody.is_none()
            && self.accounts.allowed.contains(account)
            && self.accounts.bridges.contains(&(*account, device))
            && self
                .accounts
                .sources
                .get(account)
                .is_some_and(|pins| pins.contains(issuer))
            && !self.accounts.revoked(&Scope {
                account: hex::encode(account),
                device: hex::encode(device),
                mailbox: String::new(),
            })
    }

    pub(super) fn with_upstream_account<T>(
        &self,
        account: &[u8; 32],
        issuer: &[u8; 32],
        operation: impl FnOnce() -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        let _writer = self.denial_writer.lock().expect("denial writer");
        if !self.upstream_account_allowed(account, issuer) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        operation()
    }

    pub(super) fn record_denial(
        &self,
        account: &str,
        device: &str,
        signature: &str,
        issuer: Option<&[u8; 32]>,
    ) -> Result<(), Error> {
        let account_key = decode::<32>(account)?;
        let device_key = decode::<32>(device)?;
        let sources = self
            .accounts
            .sources
            .get(&account_key)
            .ok_or(StatusCode::FORBIDDEN)?;
        let proof = decode(signature)?;
        let message = format!("mesh-talk-office-deny-v1\n{account}\n{device}");
        if account
            .bytes()
            .chain(device.bytes())
            .any(|b| b.is_ascii_uppercase())
            || !sources.iter().any(|source| {
                issuer.is_none_or(|expected| expected == source)
                    && DeviceIdentity::verify(source, message.as_bytes(), &proof)
            })
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let pair = (account.to_owned(), device.to_owned());
        let _writer = self.denial_writer.lock().expect("denial writer");
        let denied = self.accounts.denied.lock().expect("device exclusions");
        if denied.contains(&pair) {
            return Ok(());
        }
        if denied.len() >= 256 {
            return Err(StatusCode::INSUFFICIENT_STORAGE);
        }
        drop(denied);
        if let Some(public) = &self.public_custody {
            public
                .deny_device(&account_key, &device_key)
                .map_err(public_rejection)?;
        } else {
            let file = self.exclusions.join(format!("{account}.{device}"));
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(file)
                .and_then(|f| f.sync_all())
                .or_else(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        Ok(())
                    } else {
                        Err(e)
                    }
                })
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            self.snapshots
                .lock()
                .expect("phone snapshot")
                .retain(|scope, _| scope.account != account || scope.device != device);
        }
        self.accounts
            .denied
            .lock()
            .expect("device exclusions")
            .insert(pair);
        self.denial_change.send_replace(());
        Ok(())
    }

    pub(super) fn upstream_phone_allowed(&self, account: &str, mailbox: &str, phone: &str) -> bool {
        let id = Scope {
            account: account.into(),
            device: phone.into(),
            mailbox: mailbox.into(),
        };
        let actor = Scope {
            device: hex::encode(self.identity.public().ed25519_pub),
            ..id.clone()
        };
        self.public_custody.is_none()
            && self.directory.is_some()
            && self.phone_allowed(&id)
            && self.bridge_allowed(&actor)
    }

    fn phone_allowed(&self, id: &Scope) -> bool {
        !self.revoked.contains(id)
            && !self.accounts.revoked(id)
            && (self.devices.contains(id) || self.paired_mailbox(id))
    }

    fn bridge_allowed(&self, scope: &Scope) -> bool {
        !self.revoked.contains(scope)
            && !self.accounts.revoked(scope)
            && (self.accounts.bridge(scope)
                || (self.grants.contains(scope) && !self.devices.contains(scope)))
    }

    pub(super) fn with_upstream_phone<T>(
        &self,
        account: &str,
        mailbox: &str,
        phone: &str,
        operation: impl FnOnce() -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        let _writer = self.denial_writer.lock().expect("denial writer");
        if !self.upstream_phone_allowed(account, mailbox, phone) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        operation()
    }

    pub(super) fn forward_upstream_presence(
        &self,
        account: &str,
        mailbox: &str,
        packet: &str,
    ) -> Option<Value> {
        let actor = Scope {
            account: account.into(),
            device: hex::encode(self.identity.public().ed25519_pub),
            mailbox: mailbox.into(),
        };
        self.presence(&actor, packet, None)
            .ok()
            .map(|Json(result)| result)
    }

    pub(super) fn activate_upstream_phone(
        &self,
        account: &str,
        mailbox: &str,
        phone: &[u8; 32],
        progress: &mesh_talk_core::postoffice::office_ingress::OfficeIngress,
        packet: &str,
    ) -> std::io::Result<Option<Value>> {
        // Serialize acceptance and its durable boundary with local device denial.
        let phone_key = hex::encode(phone);
        self.with_upstream_phone(account, mailbox, &phone_key, || {
            let actor = Scope {
                account: account.into(),
                device: hex::encode(self.identity.public().ed25519_pub),
                mailbox: mailbox.into(),
            };
            match self.presence(&actor, packet, Some(&phone_key)) {
                Ok(Json(result)) => {
                    progress
                        .activate_export(phone)
                        .map_err(std::io::Error::other)?;
                    Ok(Some(result))
                }
                Err(_) => Ok(None),
            }
        })
    }

    pub(super) fn subscribe_denials(&self) -> tokio::sync::watch::Receiver<()> {
        self.denial_change.subscribe()
    }

    fn presence(
        &self,
        scope: &Scope,
        packet: &str,
        phone: Option<&str>,
    ) -> Result<Json<Value>, Error> {
        if packet.len() > 8192 {
            return Err(StatusCode::BAD_REQUEST);
        }
        let value: Value = serde_json::from_str(packet).map_err(|_| StatusCode::BAD_REQUEST)?;
        let raw = field(&value, "lease")?;
        let sig = decode::<64>(field(&value, "signature")?)?;
        let lease: Lease = serde_json::from_str(raw).map_err(|_| StatusCode::BAD_REQUEST)?;
        let id = Scope {
            account: lease.account,
            device: lease.device,
            mailbox: lease.mailbox,
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let a = lease.announce;
        if !scope.matches_presence(&id, phone)
            || !self.phone_allowed(&id)
            || (scope != &id && !self.bridge_allowed(scope))
            || lease.expires <= now
            || lease.expires > now + 15
            || decode::<16>(&lease.target).is_err()
            || hex::encode(a.ed25519_pub) != id.device
            || a.post_office
            || !a.valid_presence()
            || !a
                .account_cert
                .as_ref()
                .is_some_and(|c| hex::encode(c.account_ed25519_pub) == id.account)
            || !DeviceIdentity::verify(
                &a.ed25519_pub,
                format!("mesh-talk-office-presence-v1\n{raw}").as_bytes(),
                &sig,
            )
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let directory = self.directory.as_ref().ok_or(StatusCode::NOT_FOUND)?;
        // The optional interest list is separately signed so deployed bridges
        // that deny unknown fields in the original lease can still serve it.
        let page = if self.accounts.admits(&id) && value.get("watch").is_some() {
            let watch = field(&value, "watch")?;
            let signature = decode::<64>(field(&value, "watchSignature")?)?;
            if !DeviceIdentity::verify(
                &a.ed25519_pub,
                format!("mesh-talk-office-watch-v2\n{raw}\n{watch}").as_bytes(),
                &signature,
            ) {
                return Err(StatusCode::FORBIDDEN);
            }
            let (through, rows): (u64, Vec<String>) =
                serde_json::from_str(watch).map_err(|_| StatusCode::BAD_REQUEST)?;
            if rows.len() > mesh_talk_protocol::mailbox::browser::availability::MAX_INTERESTS
                || rows.iter().any(|tag| decode::<32>(tag).is_err())
            {
                return Err(StatusCode::BAD_REQUEST);
            }
            Some((
                through,
                rows.into_iter().collect::<std::collections::HashSet<_>>(),
            ))
        } else {
            None
        };
        let (peer, peers) = directory.register_phone_page(
            a,
            lease.expires,
            &lease.target,
            value["targetAccount"]
                .as_str()
                .filter(|id| decode::<16>(id).is_ok()),
            page.as_ref().map(|(through, rows)| (*through, rows)),
        );
        let mut result = json!({"peer":peer,"expires":lease.expires});
        if page.is_some() {
            result["peers"] = json!(peers);
        }
        Ok(Json(result))
    }

    fn subscribe_mail_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        match &self.public_custody {
            Some(custody) => custody.subscribe_changes(),
            None => self.store.subscribe_changes(),
        }
    }

    fn watch_snapshot(
        &self,
        account: &[u8; 32],
        scopes: &[ConversationId],
    ) -> Result<Vec<OfficeMailboxStamp>, LogError> {
        match &self.public_custody {
            Some(custody) => {
                let mailboxes = scopes
                    .iter()
                    .map(|scope| *scope.as_bytes())
                    .collect::<Vec<_>>();
                Ok(custody
                    .watch_cursors(account, &mailboxes)?
                    .into_iter()
                    .map(OfficeMailboxStamp::Public)
                    .collect())
            }
            None => Ok(self
                .store
                .mailbox_watch_snapshot(scopes)?
                .into_iter()
                .map(OfficeMailboxStamp::Lan)
                .collect()),
        }
    }

    fn inventory(&self, scope: &Scope) -> Result<Json<Value>, StatusCode> {
        let _authority = self.denial_writer.lock().expect("denial writer");
        let public = self.public_custody.as_ref().ok_or(StatusCode::FORBIDDEN)?;
        if !self.bridge_allowed(scope) {
            return Err(StatusCode::FORBIDDEN);
        }
        let account = decode::<32>(&scope.account)?;
        let mailboxes = public
            .inventory(&account)
            .map_err(public_rejection)?
            .into_iter()
            .map(hex::encode)
            .collect::<Vec<_>>();
        let mut devices = self
            .accounts
            .revoked
            .iter()
            .filter(|(a, _)| a == &account)
            .map(|(_, d)| hex::encode(d))
            .collect::<HashSet<_>>();
        devices.extend(
            self.accounts
                .denied
                .lock()
                .expect("device exclusions")
                .iter()
                .filter(|(a, _)| a == &scope.account)
                .map(|(_, d)| d.clone()),
        );
        if devices.len() > 256 {
            return Err(StatusCode::INSUFFICIENT_STORAGE);
        }
        let denied=devices.into_iter().map(|device|{
            let proof=format!("mesh-talk-office-deny-v1\n{}\n{device}",scope.account);
            json!({"account":scope.account,"device":device,"signature":hex::encode(self.identity.sign(proof.as_bytes()))})
        }).collect::<Vec<_>>();
        Ok(Json(json!({"mailboxes":mailboxes,"denied":denied})))
    }

    fn public_exchange(
        &self,
        custody: &PublicCustody,
        scope: &Scope,
        wire: Option<Vec<u8>>,
        after: i64,
        with_expiry: bool,
        deadline: Option<i64>,
    ) -> Result<Json<Value>, StatusCode> {
        let account = decode::<32>(&scope.account)?;
        let mailbox = decode::<32>(&scope.mailbox)?;
        use mesh_talk_protocol::mailbox::browser::{PublicWriter, public_writer};
        let access = match public_writer(
            self.accounts.bridge(scope),
            self.watchers.contains_key(scope),
            self.accounts.admits(scope),
        ) {
            PublicWriter::AccountBridge => Access::AccountBridge,
            PublicWriter::ScopedBridge if self.push.get().is_some() => {
                Access::ScopedBridge(decode(&scope.device)?)
            }
            PublicWriter::AccountPhone => Access::AccountPhone,
            PublicWriter::ScopedBridge | PublicWriter::Scoped => Access::Scoped,
        };
        if let Some(wire) = wire {
            let (cursor, expires, change) = custody
                .deposit_until(&account, &mailbox, &wire, access, deadline)
                .map_err(public_rejection)?;
            if let Some(change) = change {
                let (kind, account_route) = match change {
                    DepositChange::RouteAdded => ("changed", true),
                    DepositChange::MailAdded { account_route } => ("mail", account_route),
                };
                self.sessions.publish(scope, kind, account_route);
            }
            return Ok(self.receipt(scope, &hex::encode(&wire[..32]), cursor, expires));
        }
        let page = custody
            .read_page(&account, &mailbox, after, access, &decode(&scope.device)?)
            .map_err(public_rejection)?;
        Ok(self.mail_page_response(scope, page, with_expiry))
    }

    fn receipt(&self, scope: &Scope, id: &str, cursor: i64, expires: u64) -> Json<Value> {
        let proof = custody_text(
            &scope.account,
            &scope.mailbox,
            id,
            &cursor.to_string(),
            &expires.to_string(),
        );
        Json(json!({
            "id": id, "cursor": cursor, "expires": expires,
            "signature": hex::encode(self.identity.sign(proof.as_bytes()))
        }))
    }

    fn exchange(
        &self,
        scope: Scope,
        wire: Option<Vec<u8>>,
        after: i64,
        with_expiry: bool,
        deadline: Option<i64>,
    ) -> Result<Json<Value>, StatusCode> {
        // The lock order is denial writer, current grants, then storage. A
        // bridge may have lost authority after a certified phone signed.
        let _authority = self.denial_writer.lock().expect("denial writer");
        if !self.phone_allowed(&scope) && !self.bridge_allowed(&scope) {
            return Err(StatusCode::FORBIDDEN);
        }
        if let Some(custody) = &self.public_custody {
            return self.public_exchange(custody, &scope, wire, after, with_expiry, deadline);
        }
        let conversation = ConversationId::new(decode::<32>(&scope.mailbox)?);
        let mut store = self.store.clone();
        if let Some(wire) = wire {
            let event: Event = bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .with_limit(65519)
                .reject_trailing_bytes()
                .deserialize(&wire)
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            if event.conversation_id != conversation {
                return Err(StatusCode::FORBIDDEN);
            }
            let event_id = event.id;
            if let Some(end) = deadline {
                store
                    .ingest_bridge(&event, end as u64)
                    .map_err(custody_rejection)?;
            } else {
                store.ingest(event).map_err(custody_rejection)?;
            }
            let (cursor, expires) = store
                .browser_mail_receipt(&conversation, &event_id)
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                .ok_or(StatusCode::INSUFFICIENT_STORAGE)?;
            Ok(self.receipt(&scope, &event_id.to_hex(), cursor, expires))
        } else {
            let page = store
                .browser_mail_page(&conversation, after)
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            Ok(self.mail_page_response(&scope, page, with_expiry))
        }
    }

    fn mail_page_response(
        &self,
        scope: &Scope,
        page: BrowserMailPage,
        with_expiry: bool,
    ) -> Json<Value> {
        let items = page
            .items
            .into_iter()
            .map(|item| {
                let id = hex::encode(item.id);
                let mut row = if with_expiry {
                    self.receipt(scope, &id, item.cursor, item.expires_ms).0
                } else {
                    json!({"id": id,"cursor": item.cursor})
                };
                row["event"] = json!(hex::encode(item.wire));
                row
            })
            .collect::<Vec<_>>();
        Json(json!({ "items": items, "more": page.more }))
    }
}

fn public_rejection(error: LogError) -> StatusCode {
    match error {
        LogError::RelayCopyRetired => StatusCode::GONE,
        LogError::RelayMailboxUnavailable => StatusCode::FORBIDDEN,
        LogError::AdmissionRejected(_) => StatusCode::BAD_REQUEST,
        LogError::RelayCapacityUnavailable => StatusCode::INSUFFICIENT_STORAGE,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

fn custody_rejection(error: LogError) -> StatusCode {
    match error {
        LogError::RelayCopyRetired => StatusCode::GONE,
        LogError::RelayCapacityUnavailable => StatusCode::INSUFFICIENT_STORAGE,
        _ => StatusCode::UNPROCESSABLE_ENTITY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn paired_upstreams_require_explicit_pins_and_share_durable_denials() {
        use crate::office_upstream::OfficeConnector;
        use mesh_talk_core::storage::profile::ProfileStorageLease;
        let root = tempfile::tempdir().unwrap();
        let relay = DeviceIdentity::generate();
        let (ed, x) = relay.secret_bytes();
        let device = hex::encode(relay.public().ed25519_pub);
        let store = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "test-password",
            relay,
        )
        .unwrap();
        let account = hex::encode([23; 32]);
        let issuers = [DeviceIdentity::generate(), DeviceIdentity::generate()];
        let pins = issuers.each_ref().map(|i| i.public().ed25519_pub);
        let paths = [0, 1].map(|i| {
            let path = root.path().join(format!("upstream-{i}.json"));
            std::fs::write(
                &path,
                json!({"url": format!("https://office{i}.example"),
                "account":account,"key":hex::encode(pins[i]),"discover":true,"publish":true})
                .to_string(),
            )
            .unwrap();
            path
        });
        let grants = root.path().join("grants.json");
        let open = |additional: Vec<String>| {
            std::fs::write(&grants, json!([
                {"role":"account","account":account},
                {"role":"account-bridge","account":account,"device":device},
                {"role":"revocation-source","account":account,"key":hex::encode(pins[0]),"additional":additional},
            ]).to_string()).unwrap();
            router(
                store.clone(),
                DeviceIdentity::from_secret_bytes(ed, x),
                &grants,
                None,
                "https://example.org".parse().unwrap(),
                None,
                None,
            )
            .map(|(_, office)| office)
        };
        let connectors = |office| OfficeConnector::open_all(&paths, ed, x, &store, Some(office));
        assert!(connectors(open(vec![]).unwrap()).is_err());
        assert!(open(vec![hex::encode(pins[0])]).is_err());
        let office = open(vec![hex::encode(pins[1])]).unwrap();
        assert_eq!(connectors(office.clone()).unwrap().len(), 2);
        let proof = hex::encode(
            issuers[1].sign(format!("mesh-talk-office-deny-v1\n{account}\n{device}").as_bytes()),
        );
        assert!(
            office
                .record_denial(&account, &device, &proof, Some(&pins[0]))
                .is_err()
        );
        assert_eq!(connectors(office.clone()).unwrap().len(), 2);
        office
            .record_denial(&account, &device, &proof, Some(&pins[1]))
            .unwrap();
        assert!(connectors(office).is_err());
        assert!(connectors(open(vec![hex::encode(pins[1])]).unwrap()).is_err());
    }

    #[test]
    fn presence_lease_must_match_account_mailbox_and_requested_phone() {
        let scope = Scope {
            account: "a".into(),
            mailbox: "mail".into(),
            device: "bridge".into(),
        };
        let mut lease = Scope {
            device: "phone".into(),
            ..scope.clone()
        };
        assert!(scope.matches_presence(&lease, None));
        assert!(scope.matches_presence(&lease, Some("phone")));
        assert!(!scope.matches_presence(&lease, Some("other")));
        lease.account = "other".into();
        assert!(!scope.matches_presence(&lease, None));
        lease.account.clone_from(&scope.account);
        lease.mailbox = "other".into();
        assert!(!scope.matches_presence(&lease, None));
    }

    #[test]
    fn public_challenge_windows_reset_without_spending_another_scopes_nonce() {
        let mut state = Challenges::default();
        let scope = Scope {
            account: "first".into(),
            device: "device".into(),
            mailbox: "mail".into(),
        };
        let other = Scope {
            account: "second".into(),
            ..scope.clone()
        };
        for _ in 0..60 {
            assert_eq!(
                state.public_lifetime(&scope, 59_999),
                Ok(Duration::from_secs(30))
            );
        }
        assert_eq!(
            state.public_lifetime(&scope, 59_999),
            Err(StatusCode::TOO_MANY_REQUESTS)
        );
        assert!(state.public_lifetime(&other, 59_999).is_ok());
        assert!(state.public_lifetime(&scope, 60_000).is_ok());
        assert_eq!(state.devices, 1);
        state.pending.insert(
            "proof".into(),
            (scope.clone(), Instant::now() + Duration::from_secs(30)),
        );
        assert!(!state.consume("proof", &other));
        assert!(state.consume("proof", &scope));
        assert!(!state.consume("proof", &scope));
    }

    #[tokio::test]
    async fn public_storage_pause_skips_identity_io_only_for_the_affected_client() {
        use mesh_talk_core::{lan_https, postoffice::mailbox_http::MailboxHttp};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let root = tempfile::tempdir().unwrap();
        let (tls, ca) = lan_https::identity(&root.path().join("cert"), "localhost").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!(
            "https://localhost:{}",
            listener.local_addr().unwrap().port()
        );
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        let endpoint = Router::new()
            .route(
                "/v1/identity",
                post(move || async move {
                    count.fetch_add(1, Ordering::Relaxed);
                    Json(json!({}))
                }),
            )
            .route(
                "/v1/challenge",
                post(|| async {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        [
                            ("Mesh-Talk-Unavailable", "storage-quota"),
                            ("Retry-After", "999"),
                        ],
                    )
                }),
            )
            .route(
                "/v1/read",
                post(|| async { StatusCode::SERVICE_UNAVAILABLE }),
            );
        let (halt, stopped) = tokio::sync::oneshot::channel::<()>();
        let service = tokio::spawn(lan_https::serve(listener, tls, endpoint, stopped));
        let client = MailboxHttp::new(&origin, [1; 32], Some(&ca)).unwrap();
        let other = MailboxHttp::new(&origin, [2; 32], Some(&ca)).unwrap();
        let body = json!({});
        assert!(client.post("read", &body).await.is_err());
        client.post("identity", &body).await.unwrap();
        assert!(client.post("challenge", &body).await.is_err());
        for _ in 0..10 {
            assert_eq!(
                client.post("identity", &body).await.unwrap_err().kind(),
                std::io::ErrorKind::ConnectionRefused
            );
        }
        other.post("identity", &body).await.unwrap();
        assert_eq!(hits.load(Ordering::Relaxed), 2);
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(300)).await;
        tokio::time::resume();
        client.post("identity", &body).await.unwrap();
        assert_eq!(hits.load(Ordering::Relaxed), 3);
        halt.send(()).unwrap();
        service.await.unwrap();
    }

    #[tokio::test]
    async fn public_device_mailbox_uses_only_device_grants_and_replays_after_failed_commit() {
        use mesh_talk_core::{
            eventlog::EventKind,
            identity::account::Account,
            lan_https,
            postoffice::{mailbox_http::MailboxHttp, opaque::RelayMailbox},
            storage::profile::ProfileStorageLease,
        };
        use std::io;
        let root = tempfile::tempdir().unwrap();
        let office = DeviceIdentity::generate();
        let office_identity = office.public();
        let pin = office_identity.ed25519_pub;
        let (ed, x) = office.secret_bytes();
        let sender = DeviceIdentity::generate();
        let reader = DeviceIdentity::generate();
        let account = Account::generate();
        let mailbox = RelayMailbox::federated(&sender, &reader.public()).unwrap();
        let mailbox_id = hex::encode(mailbox.id().as_bytes());
        let certify = |d: &DeviceIdentity| account.certify(&d.public().ed25519_pub);
        let grant = |d: &DeviceIdentity| {
            let cert = certify(d);
            json!({"role":"device","account":hex::encode(cert.account_ed25519_pub),
                "device":hex::encode(cert.device_ed25519_pub),"certificate":hex::encode(cert.signature),"mailbox":mailbox_id})
        };
        let grants = root.path().join("grants.json");
        let contact = DeviceIdentity::generate();
        let mut desktop_grant = grant(&sender);
        let contact_box = RelayMailbox::federated(&sender, &contact.public()).unwrap();
        desktop_grant["mailbox"] = json!(hex::encode(contact_box.id().as_bytes()));
        std::fs::write(
            &grants,
            json!([grant(&sender), grant(&reader), desktop_grant]).to_string(),
        )
        .unwrap();
        let mut storage = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "test-password",
            office,
        )
        .unwrap();
        let public = storage.enable_public_custody().unwrap();
        let (endpoint, _) = router(
            storage,
            DeviceIdentity::from_secret_bytes(ed, x),
            &grants,
            None,
            "https://example.org".parse().unwrap(),
            None,
            Some(public),
        )
        .unwrap();
        let (tls, ca) = lan_https::identity(&root.path().join("cert"), "localhost").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!(
            "https://localhost:{}",
            listener.local_addr().unwrap().port()
        );
        let (stop, done) = tokio::sync::oneshot::channel::<()>();
        let service = tokio::spawn(lan_https::serve(listener, tls, endpoint, done));
        let client = MailboxHttp::new(&origin, pin, Some(&ca)).unwrap();
        let wrong = MailboxHttp::new(&origin, [7; 32], Some(&ca)).unwrap();
        let peer = reader.public();
        assert!(
            client
                .device_mailbox(&sender, certify(&reader), &peer)
                .is_err()
        );
        let message = Event::new(
            &sender,
            ConversationId::new([9; 32]),
            1,
            vec![],
            1,
            1,
            EventKind::Message,
            vec![3; 128],
        );
        let wrong_pin = wrong
            .device_mailbox(&sender, certify(&sender), &peer)
            .unwrap();
        assert_eq!(
            wrong_pin.deposit(&message).await.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        let unauthorized = Account::generate().certify(&sender.public().ed25519_pub);
        let denied = client.device_mailbox(&sender, unauthorized, &peer).unwrap();
        assert_eq!(
            denied.deposit(&message).await.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        let writer = client
            .device_mailbox(&sender, certify(&sender), &peer)
            .unwrap();
        // Withdrawing permission between challenge and submission must not
        // disclose the event or produce a successful hold.
        let checks = std::sync::atomic::AtomicUsize::new(0);
        let revoke = || {
            if checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 2 {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                Ok(())
            }
        };
        assert_eq!(
            client
                .device_mailbox(&sender, certify(&sender), &peer)
                .unwrap()
                .authorized_by(&revoke)
                .deposit(&message)
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            writer
                .read(0, |_, _, _| panic!("retired submission"))
                .await
                .unwrap(),
            (0, false)
        );
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::Message;
        let listener = client
            .device_mailbox(&reader, certify(&reader), &sender.public())
            .unwrap();
        let ungranted = client
            .device_mailbox(&reader, certify(&reader), &contact.public())
            .unwrap();
        assert!(matches!(ungranted.subscribe_available(&[]).await,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied));
        let (mut stream, slots) = ungranted.subscribe_available(&[listener]).await.unwrap();
        assert_eq!(slots, [1]);
        let expiry = writer.deposit(&message).await.unwrap();
        let wake = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(wake, Message::Text("changed".into()));
        drop(stream);
        assert_eq!(writer.deposit(&message).await.unwrap(), expiry);
        let open = || {
            client
                .device_mailbox(&reader, certify(&reader), &sender.public())
                .unwrap()
        };
        assert_eq!(
            open()
                .read(0, |_, _, _| Err(io::ErrorKind::StorageFull.into()))
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::StorageFull
        );
        let mut committed = Vec::new();
        let (cursor, more) = open()
            .read(0, |event, prev, next| {
                assert_eq!(prev, 0);
                committed.push((event.id, next));
                Ok(())
            })
            .await
            .unwrap();
        assert!(!more && cursor > 0);
        assert_eq!(committed, [(message.id, cursor)]);
        assert_eq!(
            open()
                .read(cursor, |_, _, _| panic!("duplicate"))
                .await
                .unwrap(),
            (cursor, false)
        );

        // A signed-in participant has its ordinary outbox and a device grant.
        // It has neither an office store nor a Noise route to an office.
        use mesh_talk_core::{
            discovery::{Announce, Roster},
            node::Node,
        };
        use tokio::sync::mpsc;
        let dir = tempfile::tempdir().unwrap();
        let target = Account::generate();
        let proof = Announce::new_with_account(&contact, &target, "Offline", 1);
        let mut roster = Roster::default();
        roster.update(&proof, "127.0.0.1".parse().unwrap(), &sender.user_id());
        let (sign, exchange) = sender.secret_bytes();
        let desktop = Node::open_with_account(
            DeviceIdentity::from_secret_bytes(sign, exchange),
            Account::from_secret_bytes(account.secret_bytes()),
            Arc::new(std::sync::Mutex::new(roster)),
            mpsc::unbounded_channel().0,
            mpsc::unbounded_channel().0,
            mpsc::unbounded_channel().0,
            &dir.path().join("events.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        let mut settings = json!({"account":hex::encode(account.public().ed25519_pub),"device":hex::encode(reader.public().ed25519_pub),
            "url":origin,"office":office_identity,"peers":[contact.public()],"send":true,"receive":true});
        let configure =
            |routes: Value| desktop.configure_public_mailboxes(&routes.to_string(), Some(&ca));
        assert!(!configure(json!([settings])).unwrap());
        settings["device"] = json!(hex::encode(sender.public().ed25519_pub));
        // Fail before disclosure at the first office. The remaining route
        // must accept the original outbox event within this same flush.
        let fallback_tls = lan_https::identity(&root.path().join("cert"), "localhost")
            .unwrap()
            .0;
        let offline = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut first = settings.clone();
        first["url"] = json!(format!(
            "https://localhost:{}",
            offline.local_addr().unwrap().port()
        ));
        first["office"] = json!(DeviceIdentity::generate().public());
        let mut duplicate = first.clone();
        duplicate["url"] = json!(format!("{origin}/"));
        assert!(configure(json!([settings, duplicate])).is_err());
        duplicate = first.clone();
        duplicate["office"] = json!(office_identity);
        assert!(configure(json!([settings, duplicate])).is_err());
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits = attempts.clone();
        let unavailable = axum::Router::new().route(
            "/v1/identity",
            axum::routing::post(move || async move {
                hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                StatusCode::SERVICE_UNAVAILABLE
            }),
        );
        let (halt, stopped) = tokio::sync::oneshot::channel::<()>();
        let failed_service = tokio::spawn(lan_https::serve(
            offline,
            fallback_tls,
            unavailable,
            stopped,
        ));
        assert!(configure(json!([first, settings])).unwrap());
        desktop.set_post_office_enabled(true);
        desktop.set_post_office_permissions(true, true);
        let logical = desktop
            .enqueue_to_account(&target.account_id(), b"desktop HTTPS", None)
            .await
            .unwrap();
        desktop.flush_delivery(logical).await;
        assert_eq!(attempts.load(std::sync::atomic::Ordering::Relaxed), 1);
        let mut deposited = 0;
        client
            .device_mailbox(&sender, certify(&sender), &contact.public())
            .unwrap()
            .read(0, |event, _, _| {
                assert_eq!(event.author.ed25519_pub(), &sender.public().ed25519_pub);
                assert!(event.verify_signature());
                deposited += 1;
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(deposited, 1);
        assert_eq!(
            desktop.delivery_status(logical),
            Some(mesh_talk_core::node::DeliveryStatus::Awaiting)
        );
        assert!(
            desktop
                .account_delivery_custody(&target.account_id(), &[logical])
                .contains_key(&logical)
        );
        let second = desktop
            .enqueue_to_account(&target.account_id(), b"second message", None)
            .await
            .unwrap();
        desktop.flush_delivery(second).await;
        assert!(
            desktop
                .account_delivery_custody(&target.account_id(), &[second])
                .contains_key(&second)
        );
        assert_eq!(attempts.load(std::sync::atomic::Ordering::Relaxed), 1);
        halt.send(()).unwrap();
        failed_service.await.unwrap();
        stop.send(()).unwrap();
        service.await.unwrap();
    }

    #[tokio::test]
    async fn public_custody_http_scopes_the_same_event_to_its_granted_account() {
        custody_round_trip(false).await;
    }

    #[tokio::test]
    async fn restored_public_custody_keeps_original_receipt_and_revocations() {
        custody_round_trip(true).await;
    }

    async fn custody_round_trip(restored: bool) {
        use mesh_talk_core::{
            eventlog::EventKind, postoffice::opaque::RelayMailbox,
            storage::profile::ProfileStorageLease,
        };

        let root = tempfile::tempdir().unwrap();
        let node_identity = DeviceIdentity::generate();
        let office_key = node_identity.public().ed25519_pub;
        let (ed, x) = node_identity.secret_bytes();
        let sender = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let mailbox = RelayMailbox::federated(&sender, &recipient.public()).unwrap();
        let event = mailbox
            .wrap(&Event::new(
                &sender,
                ConversationId::new([31; 32]),
                1,
                vec![],
                1,
                1,
                EventKind::Message,
                vec![3; 128],
            ))
            .unwrap();
        let mailbox = hex::encode(event.conversation_id.as_bytes());
        let device = hex::encode(sender.public().ed25519_pub);
        let first = hex::encode([12; 32]);
        let second = hex::encode([24; 32]);
        let grants = root.path().join("grants.json");
        let authority = DeviceIdentity::generate();
        let grant = |account: &str| {
            json!({
                "role": "bridge", "account": account, "device": device, "mailbox": mailbox,
            })
        };
        let wire = bincode::serialize(&event).unwrap();
        let expires = 4_000_000_000_000_u64;
        let revoked_device = "39".repeat(32);
        let mut rules = vec![
            grant(&second),
            json!({"role":"revocation-source","account":first,"key":hex::encode(authority.public().ed25519_pub)}),
        ];
        if restored {
            let key = root.path().join("device");
            let password = root.path().join("password");
            let archive = root.path().join("snapshot");
            std::fs::write(&password, "test-password").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&password, std::fs::Permissions::from_mode(0o600))
                    .unwrap();
            }
            let payload = json!({
                "version":1,"account":first,"origin":"https://example.org",
                "identity":hex::encode(office_key),"pushKey":null,"cursor":42,
                "state":{
                    "account_access":[],"account_bridges":[],"alerts":[],
                    "bridges":[[device,mailbox]],"directory":[],
                    "grants":[[device,mailbox],[revoked_device,mailbox]],
                    "mail":[[7,mailbox,hex::encode(&wire[..32]),hex::encode(&wire),expires]],
                    "paired_access":[],"passkey":[],"revoked":[[revoked_device]],
                    "routes":[],"settings":[]
                }
            })
            .to_string();
            let signature = hex::encode(
                node_identity
                    .sign(format!("mesh-talk-public-office-snapshot-v1\n{payload}").as_bytes()),
            );
            std::fs::write(
                &archive,
                json!({"payload":payload,"signature":signature}).to_string(),
            )
            .unwrap();
            let import = || {
                crate::office_snapshot::run_cli(
                    [
                        "office-snapshot",
                        archive.to_str().unwrap(),
                        "--account",
                        &first,
                        "--office-key",
                        &hex::encode(office_key),
                        "--origin",
                        "https://example.org",
                        "--restore-keystore",
                        key.to_str().unwrap(),
                        "--password-file",
                        password.to_str().unwrap(),
                    ]
                    .into_iter()
                    .map(std::ffi::OsString::from),
                )
            };
            mesh_talk_core::identity::keystore::save(
                &key,
                "test-password",
                &DeviceIdentity::generate(),
            )
            .unwrap();
            assert!(import().is_err());
            mesh_talk_core::identity::keystore::save(&key, "test-password", &node_identity)
                .unwrap();
            import().unwrap();
            assert!(import().is_err());
        } else {
            rules.push(grant(&first));
        }
        std::fs::write(&grants, serde_json::to_vec(&rules).unwrap()).unwrap();

        let mut storage = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "test-password",
            node_identity,
        )
        .unwrap();
        let public = storage.enable_public_custody().unwrap();
        let (endpoint, _) = router(
            storage,
            DeviceIdentity::from_secret_bytes(ed, x),
            &grants,
            None,
            if restored {
                "https://example.org"
            } else {
                "https://example.org,https://preview.example.org"
            }
            .parse()
            .unwrap(),
            None,
            Some(public),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (stop, done) = tokio::sync::oneshot::channel::<()>();
        let service = tokio::spawn(async move {
            axum::serve(listener, endpoint)
                .with_graceful_shutdown(async {
                    let _ = done.await;
                })
                .await
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        for (origin, allowed) in [
            ("https://example.org", true),
            ("https://preview.example.org", !restored),
            ("https://example.org.invalid", false),
            ("null", false),
        ] {
            let response = client
                .request(reqwest::Method::OPTIONS, format!("{base}/v1/identity"))
                .header("Origin", origin)
                .header("Access-Control-Request-Method", "POST")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status().is_success(), allowed);
            if allowed {
                assert_eq!(response.headers()["access-control-max-age"], "600");
            }
            assert_eq!(
                response
                    .headers()
                    .get("access-control-allow-origin")
                    .map(|h| h.to_str().unwrap()),
                allowed.then_some(origin)
            );
        }
        let wire_hex = hex::encode(&wire);
        let wire_hash = hex::encode(Sha256::digest(&wire));
        let post = |action: &str, body: Value| {
            client
                .post(format!("{base}/v1/{action}"))
                .header("Content-Type", "application/json")
                .body(body.to_string())
                .send()
        };
        let operation = |action: &'static str, account: String| {
            let public_device = &device;
            let public_mailbox = &mailbox;
            let sender = &sender;
            let wire_hex = &wire_hex;
            let wire_hash = &wire_hash;
            let post = &post;
            async move {
                let mut body = json!({
                    "account": account, "device": public_device, "mailbox": public_mailbox,
                });
                let response = post("challenge", body.clone()).await?.error_for_status()?;
                let challenge: Value = serde_json::from_str(&response.text().await?).unwrap();
                let nonce = challenge["nonce"].as_str().unwrap();
                let payload = if action == "deposit" {
                    body["event"] = json!(wire_hex);
                    wire_hash.as_str()
                } else {
                    body["after"] = json!(0);
                    "page-v1:0"
                };
                body["nonce"] = json!(nonce);
                let signature = sender.sign(
                    office_request_text(
                        action,
                        &account,
                        public_device,
                        public_mailbox,
                        nonce,
                        payload,
                    )
                    .as_bytes(),
                );
                body["signature"] = json!(hex::encode(signature));
                let response = post(action, body).await?.error_for_status()?;
                Ok::<_, reqwest::Error>(
                    serde_json::from_str::<Value>(&response.text().await?).unwrap(),
                )
            }
        };
        let result = async {
            if restored {
                let retained = operation("read", first.clone()).await?;
                assert_eq!(retained["items"][0]["cursor"], 7);
                assert_eq!(retained["items"][0]["event"], wire_hex);
                assert_eq!(
                    post(
                        "challenge",
                        json!({"account":first,"device":revoked_device,"mailbox":mailbox})
                    )
                    .await?
                    .status(),
                    StatusCode::FORBIDDEN
                );
            }
            let received = operation("deposit", first.clone()).await?;
            let unrelated = operation("read", second.clone()).await?;
            let retry = operation("deposit", first.clone()).await?;
            let independent = operation("deposit", second.clone()).await?;
            let read = operation("read", first.clone()).await?;
            for _ in 0..16 {
                assert_eq!(
                    post("challenge", grant(&first)).await?.status(),
                    StatusCode::OK
                );
            }
            let limited = post("challenge", grant(&first)).await?;
            assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(limited.headers()["retry-after"], "5");
            assert_eq!(
                post("challenge", grant(&second)).await?.status(),
                StatusCode::OK
            );
            let signature =
                authority.sign(format!("mesh-talk-office-deny-v1\n{first}\n{device}").as_bytes());
            let denied = post(
                "deny",
                json!({
                    "account":first,"device":device,"signature":hex::encode(signature),
                }),
            )
            .await?
            .status();
            let revoked = post("challenge", grant(&first)).await?.status();
            let permitted = post("challenge", grant(&second)).await?.status();
            Ok::<_, reqwest::Error>((
                received,
                unrelated,
                retry,
                independent,
                read,
                denied,
                revoked,
                permitted,
            ))
        }
        .await;
        let _ = stop.send(());
        service.await.unwrap().unwrap();
        let (received, unrelated, retry, independent, read, denied, revoked, permitted) =
            result.unwrap();
        assert_eq!(denied, StatusCode::OK);
        assert_eq!(revoked, StatusCode::FORBIDDEN);
        assert_eq!(permitted, StatusCode::OK);
        assert_eq!(unrelated, json!({"items":[],"more":false}));
        assert_eq!(retry, received);
        assert_eq!(received["cursor"], if restored { 7 } else { 1 });
        if restored {
            assert_eq!(received["expires"], expires);
        }
        assert_eq!(independent["cursor"], 1);
        assert_eq!(read["items"][0]["event"], wire_hex);
        assert_eq!(read["more"], false);
        for (account, receipt) in [(first, received), (second, independent)] {
            let proof = custody_text(
                &account,
                &mailbox,
                receipt["id"].as_str().unwrap(),
                &receipt["cursor"].to_string(),
                &receipt["expires"].to_string(),
            );
            assert!(DeviceIdentity::verify(
                &office_key,
                proof.as_bytes(),
                &decode(receipt["signature"].as_str().unwrap()).unwrap()
            ));
        }
    }

    #[test]
    fn quota_pressure_is_distinct_from_an_invalid_envelope() {
        assert_eq!(
            custody_rejection(LogError::RelayCapacityUnavailable),
            StatusCode::INSUFFICIENT_STORAGE
        );
        assert_eq!(
            custody_rejection(LogError::BadSignature),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    #[tokio::test]
    async fn proxy_loopback_requires_separate_account_consent_and_rejects_lan_controls() {
        use mesh_talk_core::{identity::account::Account, storage::profile::ProfileStorageLease};
        let root = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();

        let (ed, x) = identity.secret_bytes();
        let store = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "test-password",
            identity,
        )
        .unwrap();
        let phone = DeviceIdentity::generate();
        let cert = Account::generate().certify(&phone.public().ed25519_pub);
        let account = hex::encode(cert.account_ed25519_pub);
        let device = hex::encode(cert.device_ed25519_pub);
        let grants = root.path().join("grants.json");
        std::fs::write(
            &grants,
            json!([{"role":"account","account":account}]).to_string(),
        )
        .unwrap();
        let (endpoint, office) = router(
            store,
            DeviceIdentity::from_secret_bytes(ed, x),
            &grants,
            None,
            "https://example.org".parse().unwrap(),
            None,
            None,
        )
        .unwrap();
        let mailbox = format!("4d544633{}", "02".repeat(28));
        let body = json!({"account":account,"device":device,"mailbox":mailbox,"certificate":hex::encode(cert.signature)});
        assert!(ProxyAccess::new(vec![]).is_none());
        assert!(ProxyAccess::new(vec!["01".into()]).is_none());
        assert!(
            ProxyAccess::new(vec!["01".repeat(32)])
                .unwrap()
                .check(&office, &body)
                .is_err()
        );
        let gate = ProxyAccess::new(vec![account]).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1/", listener.local_addr().unwrap());
        let (stop, done) = tokio::sync::oneshot::channel::<()>();
        let service = tokio::spawn(mesh_talk_core::lan_https::serve_loopback(
            listener,
            endpoint.layer(axum::Extension(gate)),
            done,
        ));
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let post = |action: &str, body: &Value| {
            client
                .post(format!("{base}{action}"))
                .header("Content-Type", "application/json")
                .body(body.to_string())
        };
        assert_eq!(post("challenge", &body).send().await.unwrap().status(), 200);
        assert_eq!(
            post("challenge", &body)
                .header("origin", "https://other.example")
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        let mut restricted = body.clone();
        restricted["packet"] = json!(json!({"gateways":"00".repeat(32)}).to_string());
        for action in ["directory", "presence-bridge", "apply", "deny"] {
            assert_eq!(
                post(action, &restricted).send().await.unwrap().status(),
                403
            );
        }
        restricted["certificate"] = json!("ff".repeat(64));
        assert_eq!(
            post("challenge", &restricted)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        office
            .accounts
            .denied
            .lock()
            .unwrap()
            .insert((body["account"].as_str().unwrap().into(), device));
        assert_eq!(post("challenge", &body).send().await.unwrap().status(), 403);
        stop.send(()).unwrap();
        service.await.unwrap();
    }

    #[tokio::test]
    async fn lan_directory_requires_a_certified_account_and_fresh_proof() {
        use mesh_talk_core::{identity::account::Account, storage::profile::ProfileStorageLease};
        let root = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let pin = identity.public().ed25519_pub;
        let (ed, x) = identity.secret_bytes();
        let store = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "test-password",
            identity,
        )
        .unwrap();
        let phone = DeviceIdentity::generate();
        let cert = Account::generate().certify(&phone.public().ed25519_pub);
        let account = hex::encode(cert.account_ed25519_pub);
        let device = hex::encode(cert.device_ed25519_pub);
        let grants = root.path().join("grants.json");
        std::fs::write(
            &grants,
            json!([{"role":"account","account":account}]).to_string(),
        )
        .unwrap();
        let (_, office) = router(
            store,
            DeviceIdentity::from_secret_bytes(ed, x),
            &grants,
            None,
            "https://example.org".parse().unwrap(),
            None,
            None,
        )
        .unwrap();
        office
            .lan_directory
            .get_or_init(|| mesh_talk_core::node::LanOfficeDirectory::new(Default::default()));
        let mailbox = format!("4d544633{}", "01".repeat(28));
        let mut body = json!({"account":account,"device":device,"mailbox":mailbox});
        let request =
            |action: &str, body| handle(office.clone(), action.to_owned(), body, None, None);
        assert!(matches!(
            request("challenge", body.clone()).await,
            Err(StatusCode::FORBIDDEN)
        ));
        body["certificate"] = json!(hex::encode(cert.signature));
        let capabilities = request("challenge", body.clone()).await.unwrap().0;
        assert_eq!(capabilities["phoneSocket"], 1);
        assert_eq!(capabilities["socketProof"], 1);
        assert_eq!(capabilities["live"], 0);
        let nonce = capabilities["nonce"].as_str().unwrap().to_owned();
        let challenge = "42".repeat(32);
        let packet = json!({"gateways":challenge}).to_string();
        let digest = hex::encode(Sha256::digest(packet.as_bytes()));
        let proof = office_request_text("directory", &account, &device, &mailbox, &nonce, &digest);
        body["signature"] = json!(hex::encode(phone.sign(proof.as_bytes())));
        body["packet"] = json!(packet);
        body["nonce"] = json!(nonce);
        let response = request("directory", body.clone()).await.unwrap().0;
        let signed = json!(["mesh-talk-lan-directory-v1", challenge, []]);
        assert_eq!(response["offices"], json!([]));
        assert!(DeviceIdentity::verify(
            &pin,
            signed.to_string().as_bytes(),
            &decode::<64>(response["signature"].as_str().unwrap()).unwrap()
        ));
        assert!(matches!(
            request("directory", body.clone()).await,
            Err(StatusCode::FORBIDDEN)
        ));

        // A watched ID is not a signed RPC scope. A bridge and a phone
        // with a mismatched device or mailbox cannot borrow this socket.
        let scope = request_scope(&body).unwrap();
        let allowed = [ConversationId::new(decode(&mailbox).unwrap())];
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let exchange = |action: &str, data: &Value, phone: bool| {
            let request = json!({"id":1,"action":action,"body":data});
            mail_frame(
                &office,
                &scope,
                &allowed,
                phone.then(|| tx.clone()),
                request.to_string(),
                false,
            )
        };
        let mut probe = json!({"account":account,"device":device,"mailbox":mailbox,
            "certificate":body["certificate"],"client":challenge});
        for (key, invalid) in [
            ("device", "33".repeat(32)),
            ("account", "22".repeat(32)),
            ("mailbox", format!("4d544633{}", "02".repeat(28))),
            ("client", "00".into()),
        ] {
            let mut other = probe.clone();
            other[key] = json!(invalid);
            assert!(exchange("challenge", &other, true).await.is_none());
        }
        assert!(exchange("challenge", &probe, false).await.is_none());
        assert!(exchange("live", &body, true).await.is_none());
        probe["apply"] = json!(true);
        assert!(exchange("challenge", &probe, true).await.is_none());
        probe.as_object_mut().unwrap().remove("apply");
        let result: Value =
            serde_json::from_str(&exchange("challenge", &probe, true).await.unwrap()).unwrap();
        assert_eq!(result["status"], 200);
        let value = &result["value"];
        assert!(DeviceIdentity::verify(
            &pin,
            format!("mesh-talk-public-office-identity-v1\n{challenge}").as_bytes(),
            &decode::<64>(value["signature"].as_str().unwrap()).unwrap()
        ));
        let proof = office_request_text(
            "directory",
            &account,
            &device,
            &mailbox,
            value["nonce"].as_str().unwrap(),
            &digest,
        );
        body["signature"] = json!(hex::encode(phone.sign(proof.as_bytes())));
        body["nonce"] = value["nonce"].clone();
        for expected in [200, 403] {
            let reply: Value =
                serde_json::from_str(&exchange("directory", &body, true).await.unwrap()).unwrap();
            assert_eq!(reply["status"], expected);
        }
    }

    #[test]
    fn account_policy_covers_new_mailboxes_and_revocation_beats_admission() {
        let owner = DeviceIdentity::generate();
        let account = owner.public().ed25519_pub;
        let device = [4u8; 32];
        let proof = hex::encode(
            owner.sign(&[b"mesh-talk-device-cert-v1".as_slice(), &account, &device].concat()),
        );
        let mut policy = Accounts::default();
        let mut scope = Scope {
            account: hex::encode(account),
            device: hex::encode(device),
            mailbox: format!("4d544633{}", "01".repeat(28)),
        };
        assert!(!policy.admits(&scope));
        let rule: Rule =
            serde_json::from_value(json!({"role":"account","account":scope.account})).unwrap();
        let Rule::Account(rule) = rule else { panic!() };
        policy.insert(rule).unwrap();
        for id in ["01", "02"] {
            scope.mailbox = format!("4d544633{}", id.repeat(28));
            assert!(policy.admits(&scope) && valid_certificate(&scope, Some(&proof)));
            assert!(!valid_certificate(&scope, None));
        }
        policy
            .insert(AccountRule::Revoke {
                account: scope.account.clone(),
                device: scope.device.clone(),
            })
            .unwrap();
        assert!(!policy.admits(&scope));
        scope.device = hex::encode([5u8; 32]);
        assert!(policy.admits(&scope));
        assert!(!valid_certificate(&scope, Some(&proof)));
        scope.account = hex::encode([6u8; 32]);
        assert!(!policy.admits(&scope));
        assert!(
            serde_json::from_value::<Rule>(
                json!({"role":"account","account":scope.account,"mailbox":scope.mailbox})
            )
            .is_err()
        );
    }

    #[test]
    fn signed_inbox_watch_is_bounded_and_unique() {
        use base64::Engine;
        let scope = Scope {
            account: String::new(),
            device: String::new(),
            mailbox: format!("4d544633{}", "01".repeat(28)),
        };
        let watch = |ids: &[u8]| {
            inbox_scopes(
                &format!(
                    "inbox-v1/{}",
                    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ids)
                ),
                &scope,
            )
        };
        assert!(watch(&[0; 28]).is_err());
        assert!(watch(&[1; 28]).is_err());
        assert!(watch(&[2; 27]).is_err());
        assert!(watch(&[2; 29]).is_err());
        assert!(watch(&[2; 56]).is_err());
        let ids = (2..=65).flat_map(|id| [id; 28]).collect::<Vec<u8>>();
        assert_eq!(watch(&ids[..63 * 28]).unwrap().len(), 63);
        assert!(watch(&ids).is_err());
    }

    #[test]
    fn request_scope_requires_fixed_size_keys_and_a_federated_mailbox() {
        let key = "ab".repeat(32);
        let mailbox = format!("4d544633{}", "00".repeat(28));
        let valid = json!({"account": key, "device": key, "mailbox": mailbox, "after": 0});
        assert_eq!(request_scope(&valid).unwrap().mailbox, mailbox);
        for (field, value) in [
            ("account", json!(["nested"])),
            ("device", json!("AB".repeat(32))),
            ("device", json!("ab".repeat(31))),
            ("account", json!("zz".repeat(32))),
            ("mailbox", json!(key)),
        ] {
            let mut invalid = valid.clone();
            invalid[field] = value;
            assert!(matches!(
                request_scope(&invalid),
                Err(StatusCode::BAD_REQUEST)
            ));
        }
    }
}
