//! Opt-in HTTP adapter over the existing indexed post-office storage owner.
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderValue, Method, StatusCode, header},
    routing::post,
};
use bincode::Options;
use mesh_talk_core::{
    eventlog::{ConversationId, Event, LogError, sync::network::NetworkSyncStore},
    identity::device::DeviceIdentity,
    postoffice::{IndexedPostOffice, federation::FederationDirectory},
};
use mesh_talk_protocol::mailbox::browser::{custody_text, office_request_text, verify_certificate};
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
use tower_http::cors::CorsLayer;

#[derive(Deserialize, Clone, Eq, Hash, PartialEq)]
struct Scope {
    account: String,
    device: String,
    mailbox: String,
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
    Source { account: String, key: String },
    #[serde(rename = "revoke-device")]
    Revoke { account: String, device: String },
}
#[derive(Default)]
struct Accounts {
    bridges: HashSet<([u8; 32], [u8; 32])>,
    sources: HashMap<[u8; 32], [u8; 32]>,
    denied: Mutex<HashSet<(String, String)>>,
    allowed: HashSet<[u8; 32]>,
    revoked: HashSet<([u8; 32], [u8; 32])>,
}
impl Accounts {
    fn insert(&mut self, rule: AccountRule) -> Result<(), Error> {
        match rule {
            AccountRule::Bridge { account, device } => {
                self.bridges.insert((decode(&account)?, decode(&device)?));
            }
            AccountRule::Source { account, key } => {
                self.sources.insert(decode(&account)?, decode(&key)?);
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
struct Office {
    exclusions: std::path::PathBuf,
    denial_change: tokio::sync::watch::Sender<()>,
    denial_writer: Mutex<()>,
    accounts: Accounts,
    inbox: Option<super::office_lan::Inbox>,
    identity: DeviceIdentity,
    store: IndexedPostOffice,
    grants: HashSet<Scope>,
    devices: HashSet<Scope>,
    paired: HashSet<(String, String)>,
    revoked: HashSet<Scope>,
    directory: Option<FederationDirectory>,
    watch_capacity: tokio::sync::Semaphore,
    phone_capacity: Arc<tokio::sync::Semaphore>,
    watchers: HashMap<Scope, tokio::sync::Semaphore>,
    snapshots: Mutex<HashMap<Scope, (u64, String)>>,
    challenges: Mutex<HashMap<String, (Scope, Instant)>>,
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

pub(super) fn router(
    store: IndexedPostOffice,
    identity: DeviceIdentity,
    grants: &std::path::Path,
    directory: Option<FederationDirectory>,
    origin: HeaderValue,
    inbox: Option<super::office_lan::Inbox>,
) -> std::io::Result<Router> {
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
    let mut paired = HashSet::new();
    let mut revoked = HashSet::new();
    let mut accounts = Accounts::default();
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
                    paired.insert((grant.scope.account.clone(), grant.scope.mailbox.clone()));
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
    if let Some(lan) = &inbox {
        for device in &devices {
            let public = decode(&device.account).map_err(|_| invalid())?;
            if lan.trusts(public) && !accounts.revoked(device) && !revoked.contains(device) {
                accounts.allowed.insert(public);
            }
        }
    }
    let exclusions = grants.with_extension("denials");
    if !accounts.sources.is_empty() {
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
    Ok(Router::new()
        .route("/v1/{action}", post(handler))
        .route(
            "/v1/events",
            axum::routing::get(events).layer(axum::Extension(origin.clone())),
        )
        .layer(DefaultBodyLimit::max(128 * 1024))
        .layer(
            CorsLayer::new()
                .allow_origin(origin)
                .allow_methods([Method::POST])
                .allow_headers([header::CONTENT_TYPE]),
        )
        .with_state(Arc::new(Office {
            inbox,
            identity,
            store,
            watch_capacity: tokio::sync::Semaphore::new(4),
            phone_capacity: Arc::new(tokio::sync::Semaphore::new(4)),
            watchers,
            accounts,
            exclusions,
            denial_writer: Mutex::new(()),
            denial_change: tokio::sync::watch::channel(()).0,
            grants: allowed,
            devices,
            paired,
            revoked,
            directory,
            snapshots: Mutex::default(),
            challenges: Mutex::default(),
        })))
}
async fn events(
    State(office): State<Arc<Office>>,
    axum::Extension(origin): axum::Extension<HeaderValue>,
    lifetime: Option<axum::Extension<mesh_talk_core::lan_https::SocketLifetime>>,
    headers: axum::http::HeaderMap,
    ws: axum::extract::ws::WebSocketUpgrade,
) -> Result<axum::response::Response, Error> {
    use mesh_talk_core::browser_gateway::{protocol_proof, serve_session};
    let duplex = headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .is_some_and(|value| value.as_bytes().starts_with(b"mt-mail-v2,"));
    let protocol = if duplex { "mt-mail-v2" } else { "mt-wake-v1" };
    let mut proof: Value = protocol_proof(&headers, &origin, protocol)?;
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
        if scope.device != primary.device
            || scope.account != primary.account
            || scopes.contains(&conversation)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let _ = handler(
            State(office.clone()),
            Path("events".into()),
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
    let mut changes = office.store.subscribe_changes();
    let mut denied = office.denial_change.subscribe();
    if office.accounts.revoked(&primary) {
        return Err(StatusCode::FORBIDDEN);
    }
    let permitted = scopes.clone();
    let session = office.clone();
    let snapshot = move || {
        let store = office.store.clone();
        let scopes = scopes.clone();
        tokio::task::spawn_blocking(move || store.mailbox_watch_snapshot(&scopes))
    };
    let mut last = snapshot()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let limit = if duplex { 128 * 1024 } else { 128 };
    Ok(ws
        .protocols([protocol])
        .max_frame_size(limit)
        .max_message_size(limit)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            let publish = async move {
                while changes.changed().await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    changes.borrow_and_update();
                    let Ok(Ok(now)) = snapshot().await else { break };
                    for (i, (before, after)) in last.iter().zip(&now).enumerate() {
                        if before != after
                            && tx
                                .send(["changed", "changed/1", "changed/2"][i])
                                .await
                                .is_err()
                        {
                            return;
                        }
                    }
                    last = now;
                }
            };
            let exchange = |message| async {
                if !duplex {return None;}
                mail_frame(&session, &primary, &permitted, message).await
            };
            tokio::select! {_=denied.changed()=>{},_=publish=>{},_=serve_session(socket,lifetime,rx,exchange)=>{}}
        }))
}

/// Socket membership narrows scope. The HTTP owner still verifies every
/// signature, current grant and nonce before accessing the shared mailbox.
async fn mail_frame(
    office: &Arc<Office>,
    primary: &Scope,
    permitted: &[ConversationId],
    message: String,
) -> Option<String> {
    #[derive(Deserialize)]
    struct Request {
        action: String,
        id: u64,
        body: Value,
    }
    let Request { action, id, body } = serde_json::from_str(&message).ok()?;
    let scope = request_scope(&body).ok()?;
    if !(1..=9_007_199_254_740_991).contains(&id)
        || !matches!(action.as_str(), "read" | "deposit")
        || scope.account != primary.account
        || scope.device != primary.device
        || !permitted.contains(&ConversationId::new(decode(&scope.mailbox).ok()?))
    {
        return None;
    }
    let (status, value) = match handler(State(office.clone()), Path(action), Json(body)).await {
        Ok(Json(value)) => (200, value),
        Err(status) => (status.as_u16(), json!({})),
    };
    Some(json!({"id":id,"status":status,"value":value}).to_string())
}

async fn handler(
    State(office): State<Arc<Office>>,
    Path(action): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, Error> {
    if action == "identity" {
        let client = field(&body, "client")?;
        decode::<32>(client)?;
        let sig = office
            .identity
            .sign(format!("mesh-talk-public-office-identity-v1\n{client}").as_bytes());
        return Ok(Json(
            json!({"signature":hex::encode(sig), "publicKey":hex::encode(office.identity.public().ed25519_pub),"accountAccess":!office.accounts.allowed.is_empty()}),
        ));
    }
    if action == "deny" {
        let account = field(&body, "account")?;
        let device = field(&body, "device")?;
        let source = office
            .accounts
            .sources
            .get(&decode::<32>(account)?)
            .ok_or(StatusCode::FORBIDDEN)?;
        decode::<32>(device)?;
        if account
            .bytes()
            .chain(device.bytes())
            .any(|b| b.is_ascii_uppercase())
            || !DeviceIdentity::verify(
                source,
                format!("mesh-talk-office-deny-v1\n{account}\n{device}").as_bytes(),
                &decode(field(&body, "signature")?)?,
            )
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let pair = (account.to_owned(), device.to_owned());
        return tokio::task::spawn_blocking(move || {
            let _writer = office.denial_writer.lock().expect("denial writer");
            let denied = office.accounts.denied.lock().expect("device exclusions");
            if !denied.contains(&pair) {
                if denied.len() >= 256 {
                    return Err(StatusCode::INSUFFICIENT_STORAGE);
                }
                drop(denied);
                let file = office.exclusions.join(format!("{}.{}", pair.0, pair.1));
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
                office
                    .accounts
                    .denied
                    .lock()
                    .expect("device exclusions")
                    .insert(pair);
                office.denial_change.send_replace(());
            }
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
    let explicit = bridge || office.grants.contains(&scope);
    let account_access = office.accounts.admits(&scope);
    if !applying
        && !explicit
        && (!office.paired_mailbox(&scope) || !valid_certificate(&scope, certificate))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if action == "challenge" {
        let account_access = account_access
            && !bridge
            && !applying
            && (!explicit || office.devices.contains(&scope));
        let mut nonces = office.challenges.lock().expect("mailbox challenge");
        let now = Instant::now();
        nonces.retain(|_, (_, expires)| *expires > now);
        if nonces.len() >= 256 || nonces.values().filter(|(s, _)| s == &scope).count() >= 16 {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let mut random = [0u8; 32];
        OsRng.fill_bytes(&mut random);
        let nonce = hex::encode(random);
        nonces.insert(nonce.clone(), (scope, now + Duration::from_secs(30)));
        return Ok(Json(
            json!({"nonce":nonce,"watch":1,"events":1,"duplex":2,"multi":1,"directory":1,"accountAccess":account_access}),
        ));
    }
    let wire = match action.as_str() {
        "deposit" => {
            Some(hex::decode(field(&body, "event")?).map_err(|_| StatusCode::BAD_REQUEST)?)
        }
        "read" | "watch" | "events" | "directory" | "presence" | "apply" => None,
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
    let payload = if matches!(action.as_str(), "presence" | "directory" | "events") {
        hex::encode(Sha256::digest(field(&body, "packet")?.as_bytes()))
    } else {
        wire.as_ref()
            .map_or_else(|| after.to_string(), |w| hex::encode(Sha256::digest(w)))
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
        .remove(nonce)
        .is_some_and(|(s, t)| s == scope && t > Instant::now())
    {
        return Err(StatusCode::FORBIDDEN);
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
    if bridge && !matches!(action.as_str(), "watch" | "read" | "deposit" | "presence") {
        return Err(StatusCode::FORBIDDEN);
    }
    if action == "events" {
        if field(&body, "packet")? != r#"{"subscribe":true}"#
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
        let revision = packet["revision"].as_u64().ok_or(StatusCode::BAD_REQUEST)?;
        let mut snapshots = office.snapshots.lock().expect("phone snapshot");
        if let Some(data) = packet["data"].as_str() {
            if data.len() > 120 * 1024 || revision == 0 {
                return Err(StatusCode::BAD_REQUEST);
            }
            if snapshots.len() >= 64 && !snapshots.contains_key(&scope) {
                return Err(StatusCode::INSUFFICIENT_STORAGE);
            }
            if snapshots.get(&scope).is_none_or(|v| v.0 < revision) {
                snapshots.insert(scope.clone(), (revision, data.to_owned()));
            }
        }
        return Ok(Json(match snapshots.get(&scope) {
            Some((version, data)) if *version > revision => json!({"revision":version,"data":data}),
            Some((version, _)) => json!({"revision":version}),
            None => json!({"revision":0}),
        }));
    }
    if action == "presence" {
        return office.presence(&scope, field(&body, "packet")?);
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
        let mut changes = office.store.subscribe_changes();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let source = office.clone();
            let query = scope.clone();
            let page = tokio::task::spawn_blocking(move || source.exchange(query, None, after))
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
    tokio::task::spawn_blocking(move || office.exchange(scope, wire, after))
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
    fn paired_mailbox(&self, scope: &Scope) -> bool {
        (self.accounts.admits(scope)
            || self
                .paired
                .contains(&(scope.account.clone(), scope.mailbox.clone())))
            && !self.revoked.contains(scope)
    }
    fn presence(&self, scope: &Scope, packet: &str) -> Result<Json<Value>, Error> {
        let directory = self.directory.as_ref().ok_or(StatusCode::NOT_FOUND)?;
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
        if scope.account != id.account
            || scope.mailbox != id.mailbox
            || self.revoked.contains(&id)
            || self.accounts.revoked(&id)
            || (!self.devices.contains(&id) && !self.paired_mailbox(&id))
            || (scope != &id
                && !self.accounts.bridge(scope)
                && (!self.grants.contains(scope) || self.devices.contains(scope)))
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
        let peer = directory.register_phone(
            a,
            lease.expires,
            &lease.target,
            value["targetAccount"]
                .as_str()
                .filter(|id| decode::<16>(id).is_ok()),
        );
        Ok(Json(json!({"peer":peer,"expires":lease.expires})))
    }

    fn exchange(
        &self,
        scope: Scope,
        wire: Option<Vec<u8>>,
        after: i64,
    ) -> Result<Json<Value>, StatusCode> {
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
            store.ingest(event).map_err(custody_rejection)?;
            let (cursor, expires, _) = store
                .browser_mail(&conversation, 0, Some(event_id))
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                .ok_or(StatusCode::INSUFFICIENT_STORAGE)?;
            let id = event_id.to_hex();
            let proof = custody_text(
                &scope.account,
                &scope.mailbox,
                &id,
                &cursor.to_string(),
                &expires.to_string(),
            );
            Ok(Json(json!({
                "id": id, "cursor": cursor, "expires": expires,
                "signature": hex::encode(self.identity.sign(proof.as_bytes()))
            })))
        } else {
            let mut items = Vec::new();
            if let Some((cursor, _, event)) = store
                .browser_mail(&conversation, after, None)
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            {
                let wire =
                    bincode::serialize(&event).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                items.push(
                    json!({"id": event.id.to_hex(), "cursor": cursor, "event": hex::encode(wire)}),
                );
            }
            Ok(Json(json!({"items":items})))
        }
    }
}

fn custody_rejection(error: LogError) -> StatusCode {
    match error {
        LogError::RelayCapacityUnavailable => StatusCode::INSUFFICIENT_STORAGE,
        _ => StatusCode::UNPROCESSABLE_ENTITY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
