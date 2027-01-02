//! Loopback browser API. The operator publishes this listener using trusted HTTPS.
use crate::{
    identity::{account::DeviceCertificate, device::PublicIdentity},
    node::BrowserAccess,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderValue, Method, StatusCode, header},
    routing::post,
};
use serde::Deserialize;
use std::sync::Arc;
use tower_http::cors::CorsLayer;

pub fn https_origin(value: &str) -> Result<url::Url, String> {
    let url = url::Url::parse(value).map_err(|_| "expected a gateway HTTPS origin")?;
    if url.scheme() != "https" || url.as_str() != format!("{}/", url.origin().ascii_serialization())
    {
        return Err("expected a bare HTTPS origin".into());
    }
    Ok(url)
}

/// A deployment can serve multiple installations. Only the first origin is
/// advertised on desktop invitations. Each request still has a single origin.
#[derive(Clone, Debug)]
pub struct PwaOrigins(Vec<HeaderValue>);

impl std::str::FromStr for PwaOrigins {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        if !mesh_talk_protocol::mailbox::browser::pwa_origin_list_allowed(value) {
            return Err("Expected up to eight distinct HTTPS origins".into());
        }
        let mut allowed = Vec::new();
        for item in value.split(',') {
            if https_origin(item)?.origin().ascii_serialization() != item {
                return Err("Expected a canonical HTTPS origin".into());
            }
            allowed.push(HeaderValue::from_str(item).map_err(|_| "Invalid PWA origin")?);
        }
        Ok(Self(allowed))
    }
}

impl PwaOrigins {
    pub fn iter_origins(&self) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .map(|h| h.to_str().expect("canonical URL origin"))
    }

    fn select(&self, headers: &HeaderMap) -> Result<Option<HeaderValue>, StatusCode> {
        let mut origins = headers.get_all(header::ORIGIN).iter();
        match origins.next() {
            None => Ok(None),
            Some(value) if origins.next().is_none() && self.0.contains(value) => {
                Ok(Some(value.clone()))
            }
            _ => Err(StatusCode::FORBIDDEN),
        }
    }

    pub fn protect(self, router: Router) -> Router {
        use axum::{
            extract::Request,
            middleware::{Next, from_fn_with_state},
        };
        async fn select_origin(
            State(allowed): State<PwaOrigins>,
            mut request: Request,
            next: Next,
        ) -> Result<axum::response::Response, StatusCode> {
            if let Some(value) = allowed.select(request.headers())? {
                request.extensions_mut().insert(value);
            }
            Ok(next.run(request).await)
        }
        let cors = CorsLayer::new()
            .allow_origin(self.0.clone())
            .allow_methods([Method::POST])
            // Cache the preflight only. select_origin still runs on every
            // request, including after a policy change or a restart.
            .max_age(std::time::Duration::from_secs(600))
            .expose_headers([header::RETRY_AFTER])
            .allow_headers([header::CONTENT_TYPE]);
        router
            .layer(cors)
            .layer(from_fn_with_state(self, select_origin))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    device: PublicIdentity,
    signature: String,
}

async fn enroll(
    State(access): State<Arc<BrowserAccess>>,
    Json(request): Json<Enrollment>,
) -> Result<Json<DeviceCertificate>, StatusCode> {
    let mut signature = [0u8; 64];
    hex::decode_to_slice(request.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    access
        .enroll(request.device, signature)
        .await
        .map(Json)
        .map_err(|_| StatusCode::FORBIDDEN)
}

async fn challenge(
    State(access): State<Arc<BrowserAccess>>,
    Json(client): Json<[u8; 32]>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let (nonce, signature) = access
        .challenge(&client)
        .ok_or(StatusCode::TOO_MANY_REQUESTS)?;
    Ok(Json(
        serde_json::json!({ "nonce": nonce, "signature": hex::encode(signature), "events": 1, "availability": 1, "deviceInfo": 1 }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContactLookup {
    #[serde(default)]
    availability: bool,
    after: Option<String>,
    #[serde(default)]
    avatars: std::collections::HashMap<String, String>,
    device: PublicIdentity,
    nonce: [u8; 32],
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GatewayLookup {
    #[serde(rename = "deviceInfo")]
    device_info: Option<String>,
    device: PublicIdentity,
    nonce: [u8; 32],
    signature: String,
    revision: String,
}

async fn gateways(
    State(access): State<Arc<BrowserAccess>>,
    Json(lookup): Json<GatewayLookup>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !lookup.revision.is_empty()
        && (lookup.revision.len() != 64 || !lookup.revision.bytes().all(|v| v.is_ascii_hexdigit()))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut signature = [0; 64];
    hex::decode_to_slice(lookup.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    access
        .gateway_directory(
            &lookup.device,
            lookup.nonce,
            signature,
            &lookup.revision,
            lookup.device_info.as_deref(),
        )
        .await
        .map(Json)
        .map_err(|_| StatusCode::FORBIDDEN)
}

async fn contacts(
    State(access): State<Arc<BrowserAccess>>,
    Json(lookup): Json<ContactLookup>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let mut signature = [0; 64];
    hex::decode_to_slice(lookup.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    access
        .contacts_page_options(
            &lookup.device,
            lookup.nonce,
            signature,
            &lookup.avatars,
            lookup.after.as_deref(),
            lookup.availability,
        )
        .await
        .map(Json)
        .map_err(|_| StatusCode::FORBIDDEN)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecipientLookup {
    device: PublicIdentity,
    nonce: [u8; 32],
    target: String,
    signature: String,
}
async fn recipient(
    State(access): State<Arc<BrowserAccess>>,
    Json(lookup): Json<RecipientLookup>,
) -> Result<Json<crate::discovery::Announce>, StatusCode> {
    let mut target = [0; 16];
    let mut signature = [0; 64];
    hex::decode_to_slice(lookup.target, &mut target).map_err(|_| StatusCode::BAD_REQUEST)?;
    hex::decode_to_slice(lookup.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    access
        .recipient(&lookup.device, lookup.nonce, target, signature)
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    author: crate::discovery::Announce,
    nonce: [u8; 32],
    target: String,
    event: String,
    signature: String,
}
fn submission_status(error: Option<&crate::node::NodeError>) -> (StatusCode, &'static str) {
    use crate::node::NodeError;
    match error {
        None => (StatusCode::GATEWAY_TIMEOUT, "deadline"),
        Some(NodeError::Authorization(_)) => (StatusCode::FORBIDDEN, "authorization"),
        Some(NodeError::UnknownPeer(_)) => (StatusCode::NOT_FOUND, "no_route"),
        Some(e) if BrowserAccess::submission_busy(e) => {
            (StatusCode::SERVICE_UNAVAILABLE, "local_capacity")
        }
        Some(NodeError::Session(_)) => (StatusCode::BAD_GATEWAY, "transport"),
        _ => (StatusCode::BAD_GATEWAY, "exchange"),
    }
}

async fn submit(
    State(access): State<Arc<BrowserAccess>>,
    Json(req): Json<Submission>,
) -> Result<Json<String>, StatusCode> {
    let mut target = [0; 16];
    let mut signature = [0; 64];
    hex::decode_to_slice(req.target, &mut target).map_err(|_| StatusCode::BAD_REQUEST)?;
    hex::decode_to_slice(req.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    let event = hex::decode(req.event).map_err(|_| StatusCode::BAD_REQUEST)?;
    let failed = |error: Option<&crate::node::NodeError>| {
        let (status, reason) = submission_status(error);
        access.warn_submission(reason, status.as_u16());
        status
    };
    let receipt = tokio::time::timeout(
        std::time::Duration::from_secs(12),
        access.submit(req.author, req.nonce, target, &event, signature),
    )
    .await
    .map_err(|_| failed(None))?
    .map_err(|error| failed(Some(&error)))?;
    Ok(Json(hex::encode(receipt)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Retrieval {
    author: crate::discovery::Announce,
    nonce: [u8; 32],
    target: String,
    sequence: u64,
    signature: String,
}
async fn pull(
    State(access): State<Arc<BrowserAccess>>,
    Json(req): Json<Retrieval>,
) -> Result<Json<String>, StatusCode> {
    let mut target = [0; 16];
    let mut signature = [0; 64];
    hex::decode_to_slice(req.target, &mut target).map_err(|_| StatusCode::BAD_REQUEST)?;
    hex::decode_to_slice(req.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;

    let receipt = tokio::time::timeout(
        std::time::Duration::from_secs(12),
        access.pull(req.author, req.nonce, target, req.sequence, signature),
    )
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
    .map_err(|error| match error {
        crate::node::NodeError::Authorization(_) => StatusCode::FORBIDDEN,
        _ => StatusCode::BAD_GATEWAY,
    })?;
    Ok(Json(hex::encode(receipt)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountCommand {
    device: PublicIdentity,
    nonce: [u8; 32],
    sealed: String,
    signature: String,
}

async fn account_command(
    State(access): State<Arc<BrowserAccess>>,
    Json(req): Json<AccountCommand>,
) -> Result<Json<String>, StatusCode> {
    let mut signature = [0; 64];
    hex::decode_to_slice(req.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    let sealed = hex::decode(req.sealed).map_err(|_| StatusCode::BAD_REQUEST)?;
    tokio::time::timeout(
        std::time::Duration::from_secs(12),
        access.account_command(req.device, req.nonce, sealed, signature),
    )
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
    .map(Json)
    .map_err(|e| match e {
        crate::node::NodeError::RequestConflict => StatusCode::CONFLICT,
        crate::node::NodeError::UnknownPeer(_) => StatusCode::NOT_FOUND,
        crate::node::NodeError::Authorization(_) => StatusCode::FORBIDDEN,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    })
}

use crate::lan_https::SocketLifetime;
use axum::{
    Extension,
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    http::HeaderMap,
};
use std::time::Duration;

pub fn event_proof<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    origin: &HeaderValue,
) -> Result<T, StatusCode> {
    protocol_proof(headers, origin, "mt-wake-v1")
}

pub fn protocol_proof<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    origin: &HeaderValue,
    protocol: &str,
) -> Result<T, StatusCode> {
    if headers.get(header::ORIGIN) != Some(origin) {
        return Err(StatusCode::FORBIDDEN);
    }
    decode_protocol_proof(headers, protocol)
}

/// Dedicated office connectors have no browser origin. Never accept a
/// browser-originated subscription on the native transport endpoint.
pub fn native_protocol_proof<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    protocol: &str,
) -> Result<T, StatusCode> {
    if headers.contains_key(header::ORIGIN) {
        return Err(StatusCode::FORBIDDEN);
    }
    decode_protocol_proof(headers, protocol)
}

fn decode_protocol_proof<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    protocol: &str,
) -> Result<T, StatusCode> {
    use base64::Engine;
    let (_, proof) = headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.split_once(','))
        .filter(|(p, b)| *p == protocol && b.len() <= 4096)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(proof.trim())
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)
}

/// The producer and socket share one lifetime. Dropping either stops both.
pub async fn serve_events(
    socket: WebSocket,
    lifetime: Option<Extension<SocketLifetime>>,
    events: tokio::sync::mpsc::Receiver<&'static str>,
) {
    serve_session(socket, lifetime, events, |_| std::future::ready(None)).await;
}

/// Serialize signed operations on the socket task. No unbounded writer queue.
/// Dropping the session retires its receiver and any unfinished reply.
pub async fn serve_session<F, R>(
    mut socket: WebSocket,
    lifetime: Option<Extension<SocketLifetime>>,
    mut events: tokio::sync::mpsc::Receiver<impl Into<axum::extract::ws::Utf8Bytes>>,
    request: F,
) where
    F: Fn(String) -> R,
    R: std::future::Future<Output = Option<String>>,
{
    let shutdown = async move {
        if let Some(Extension(SocketLifetime(mut stop))) = lifetime {
            let _ = stop.changed().await;
        } else {
            std::future::pending::<()>().await
        }
    };
    tokio::pin!(shutdown);
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(55);
    let mut next = Message::Text("heartbeat-v1".into());
    loop {
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), socket.send(next)).await,
            Ok(Ok(()))
        ) {
            break;
        }
        next = tokio::select! {
            _=&mut shutdown=>break,
            _=tokio::time::sleep_until(deadline)=>break,
            msg=socket.recv()=>match msg {
                Some(Ok(Message::Text(text))) if text=="ping"=>{deadline=tokio::time::Instant::now()+Duration::from_secs(55);Message::Text("pong".into())},
                Some(Ok(Message::Text(text))) => {
                    let reply = tokio::select! {
                        _=&mut shutdown=>break,
                        _=tokio::time::sleep_until(deadline)=>break,
                        result=request(text.to_string())=>result,
                    };
                    let Some(reply)=reply else {break};
                    Message::Text(reply.into())
                },
                _=>break
            },
            change=events.recv()=>match change{Some(value)=>Message::Text(value.into()),None=>break}
        };
    }
}

// Direct roster heartbeats also refresh the phone's ten-second presence
// hints. Coalesce only these directory notifications, per connected phone.
// Keep an observed change across cancellation by another select branch.
struct PhoneRosterHints {
    changes: tokio::sync::watch::Receiver<u64>,
    pending: bool,
    next: tokio::time::Instant,
}

impl PhoneRosterHints {
    fn new(changes: tokio::sync::watch::Receiver<u64>) -> Self {
        Self {
            changes,
            pending: false,
            next: tokio::time::Instant::now(),
        }
    }

    async fn changed(&mut self) -> bool {
        if !self.pending {
            if self.changes.changed().await.is_err() {
                return false;
            }
            self.pending = true;
        }
        if self.next > tokio::time::Instant::now() {
            tokio::time::sleep_until(self.next).await;
        }
        if self.changes.has_changed().is_err() {
            return false;
        }
        self.changes.borrow_and_update();
        self.pending = false;
        self.next = tokio::time::Instant::now() + Duration::from_secs(4);
        true
    }
}

async fn desktop_events(
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    State(access): State<Arc<BrowserAccess>>,
    origin: Option<Extension<HeaderValue>>,
    lifetime: Option<Extension<SocketLifetime>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<axum::response::Response, StatusCode> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
    let proof: ContactLookup = event_proof(&headers, &origin.ok_or(StatusCode::FORBIDDEN)?.0)?;
    let mut signature = [0; 64];
    hex::decode_to_slice(proof.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    let (mut changes, roster) = access
        .subscribe_phone(&proof.device, proof.nonce, signature)
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    let mut roster = PhoneRosterHints::new(roster);
    // Legacy subscribers consume only invalidations. An opted-in socket
    // renews the unchanged online subset without rereading host storage.
    let mut stamp = (query.as_deref() == Some("fresh=1")).then(|| access.phone_directory_stamp());
    let permit = SLOTS
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let mut remarks = access.remarks.as_ref().map(|store| store.subscribe());
    let weak = Arc::downgrade(&access);
    let mut previous = *changes.borrow_and_update();
    Ok(ws
        .protocols(["mt-wake-v1"])
        .max_frame_size(128)
        .max_message_size(128)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            let (tx, rx) = tokio::sync::mpsc::channel(2);
            let publish = async move {
                loop {
                    let event = tokio::select! {
                        r = changes.changed() => {
                            if r.is_err() { break }
                            let now = *changes.borrow_and_update();
                            let old = std::mem::replace(&mut previous, now);
                            if old.state == now.state
                                && old.private_delivery == now.private_delivery
                                && old.delivery == now.delivery
                                && old.reception == now.reception
                                && old.read_receipts == now.read_receipts
                            {
                                continue;
                            }
                            "changed"
                        },
                        r = async {
                            match remarks.as_mut() {
                                Some(changes) => changes.changed().await,
                                None => std::future::pending().await,
                            }
                        } => { if r.is_err() { break } "directory" },
                        open = roster.changed() => { if !open { break } "roster" },
                        _ = tokio::time::sleep(Duration::from_secs(30)) => ""
                    };
                    let Some(access) = weak.upgrade() else { break };
                    if access.phone_authorized(&proof.device).await.is_err() {
                        break;
                    }
                    let event = if event == "roster" {
                        let same = stamp.as_mut().is_some_and(|last| {
                            let next = access.phone_directory_stamp();
                            std::mem::replace(last, next) == next
                        });
                        if same {
                            access.phone_freshness(&proof.nonce)
                        } else {
                            "directory".to_owned()
                        }
                    } else {
                        event.to_owned()
                    };
                    if !event.is_empty() && tx.send(event).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            };
            tokio::select! {_=publish=>{},_=serve_session(socket,lifetime,rx,|_| std::future::ready(None))=>{}}
        }))
}

pub fn router(access: Arc<BrowserAccess>, origins: PwaOrigins) -> Router {
    origins.protect(
        Router::new()
            .route("/v1/events", axum::routing::get(desktop_events))
            .route("/v1/enroll", post(enroll))
            .route("/v1/pull", post(pull))
            .route("/v1/challenge", post(challenge))
            .route("/v1/recipient", post(recipient))
            .route("/v1/gateways", post(gateways))
            .layer(DefaultBodyLimit::max(2048))
            .route(
                "/v1/contacts",
                post(contacts).layer(DefaultBodyLimit::max(8192)),
            )
            .route(
                "/v1/account-chat",
                post(account_command).layer(DefaultBodyLimit::max(128 * 1024)),
            )
            .route(
                "/v1/submit",
                post(submit).layer(DefaultBodyLimit::max(32 * 1024)),
            )
            .with_state(access),
    )
}

use crate::node::{Node, NodeRuntime};

/// A camera can open this URL without transmitting the invitation to the PWA host.
fn phone_url(node: &Node, app: &str, gateway: &str, code: String) -> String {
    let announce = node.signed_announce("", 0);
    let source = announce.public();
    let account = announce.account_cert.expect("own signed account");
    format!(
        "{app}/mesh-talk/pwa/#link={}.{}.{}.{}.{}",
        code,
        hex::encode(account.account_ed25519_pub),
        hex::encode(source.ed25519_pub),
        hex::encode(source.x25519_pub),
        gateway
    )
}

pub(crate) struct PhoneEndpoint {
    access: Arc<BrowserAccess>,
    app: String,
    gateway: String,
    public_root: Option<Arc<[u8]>>,
}
/// The host owns the signed-in account's private contact preferences. Calls
/// run on a blocking worker. Only the verified page subset leaves the node.
pub trait PhoneRemarks: Send + Sync {
    fn snapshot(&self) -> Result<std::collections::HashMap<String, String>, String>;
    /// Compare against the displayed remark. A concurrent edit returns false.
    fn replace(&self, account: &str, previous: &str, value: &str) -> Result<bool, String>;
    fn subscribe(&self) -> tokio::sync::watch::Receiver<()>;
}

pub(crate) type PhoneExclusions =
    Arc<dyn Fn(&Node) -> Result<std::collections::HashSet<String>, String> + Send + Sync>;

pub(crate) struct PhoneLink {
    gateway: String,
    origins: String,
    ready: tokio::sync::watch::Receiver<Option<PhoneEndpoint>>,
}

impl NodeRuntime {
    /// Install the host preference owner before the phone listener starts.
    pub fn set_phone_remarks(&mut self, store: impl PhoneRemarks + 'static) {
        self.phone_remarks = Some(Arc::new(store));
    }

    /// Before attachment the host can supply its local visibility projection.
    /// It only narrows the signed directory. It cannot grant messaging access.
    pub fn set_phone_contact_exclusions(
        &mut self,
        read: impl Fn(&Node) -> Result<std::collections::HashSet<String>, String>
        + Send
        + Sync
        + 'static,
    ) {
        self.phone_exclusions = Some(Arc::new(read));
    }

    /// The desktop host owns configuration and the installed-session barrier.
    pub fn attach_phone_gateway(
        &mut self,
        base: &std::path::Path,
        gateway: &str,
        app: &str,
        port: u16,
        installed: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), String> {
        if port == 0 {
            return Err("Invalid phone listener".into());
        }
        self.attach_phone_service(
            base,
            gateway,
            app,
            installed,
            move |router, stopped| async move {
                let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
                    .await
                    .ok()?;
                Some((None, async move {
                    let _ = axum::serve(listener, router)
                        .with_graceful_shutdown(async {
                            let _ = stopped.await;
                        })
                        .await;
                }))
            },
        )
    }

    /// The host prepares its listener after installation. Publish an invitation
    /// only when both the account grant store and listener are ready.
    pub fn attach_phone_service<Prepare, Serve>(
        &mut self,
        _base: &std::path::Path,
        gateway: &str,
        app: &str,
        mut installed: tokio::sync::watch::Receiver<bool>,
        prepare: impl FnOnce(Router, tokio::sync::oneshot::Receiver<()>) -> Prepare + Send + 'static,
    ) -> Result<(), String>
    where
        Prepare: Future<Output = Option<(Option<Arc<[u8]>>, Serve)>> + Send,
        Serve: Future<Output = ()> + Send,
    {
        let gateway = https_origin(gateway)?.origin().ascii_serialization();
        let origin: PwaOrigins = app.parse()?;
        let origins = app.to_owned();
        let app = origin
            .iter_origins()
            .next()
            .expect("nonempty allowlist")
            .to_owned();
        if self.phone_link.is_some() {
            return Err("Invalid phone listener".into());
        }
        let exclusions = self.phone_exclusions.take();
        let remarks = self.phone_remarks.take();
        let advertised = gateway.clone();
        let node = self.handle();
        let (ready, state) = tokio::sync::watch::channel(None);
        self.phone_link = Some(PhoneLink {
            gateway: gateway.clone(),
            origins,
            ready: state,
        });
        let (shutdown, mut stopped) = tokio::sync::oneshot::channel();
        self.register_graceful_host_task(
            shutdown,
            tokio::spawn(async move {
                tokio::select! {
                    _ = &mut stopped => return,
                    result = installed.wait_for(|v| *v) => if result.is_err() {return},
                }
                let mut access = BrowserAccess::prepare(node);
                access.exclusions = exclusions;
                access.remarks = remarks;
                let access = Arc::new(access);
                let router = router(access.clone(), origin);
                if let Some((public_root, serve)) = prepare(router, stopped).await {
                    let root = public_root.clone();
                    let publisher = access.clone();
                    let published = tokio::task::spawn_blocking(move || {
                        publisher.publish(&advertised, root.as_deref())
                    })
                    .await;
                    if !matches!(published, Ok(Ok(()))) {
                        return;
                    }
                    ready.send_replace(Some(PhoneEndpoint {
                        access,
                        app,
                        gateway,
                        public_root,
                    }));
                    serve.await;
                }
            }),
        );
        Ok(())
    }

    /// Session configuration, including a starting or failed listener. Only
    /// phone_gateway_origin and phone_invitation indicate actual readiness.
    pub fn phone_gateway_configuration(&self) -> Option<(&str, &str)> {
        let link = self.phone_link.as_ref()?;
        Some((&link.gateway, &link.origins))
    }

    pub fn phone_gateway_origin(&self) -> Option<String> {
        let state = &self.phone_link.as_ref()?.ready;
        state.has_changed().ok()?;
        state
            .borrow()
            .as_ref()
            .map(|endpoint| endpoint.gateway.clone())
    }

    pub fn phone_access(&self) -> Option<Arc<BrowserAccess>> {
        let state = &self.phone_link.as_ref()?.ready;
        state.has_changed().ok()?;
        Some(state.borrow().as_ref()?.access.clone())
    }

    pub fn phone_gateway_root(&self) -> Option<Arc<[u8]>> {
        let state = &self.phone_link.as_ref()?.ready;
        state.has_changed().ok()?;
        state.borrow().as_ref()?.public_root.clone()
    }

    pub fn phone_invitation(&self) -> Option<String> {
        self.with_phone_endpoint(|node, app, gateway| {
            phone_url(node, app, gateway, node.start_browser_linking())
        })
    }

    /// Only this invitation can resolve the local, payload-free receipt.
    pub fn issue_phone_invitation(&self) -> Option<(String, tokio::sync::oneshot::Receiver<()>)> {
        self.with_phone_endpoint(|node, app, gateway| {
            let (code, consumed) = node.issue_invitation(true);
            (phone_url(node, app, gateway, code), consumed)
        })
    }

    fn with_phone_endpoint<T>(&self, issue: impl FnOnce(&Node, &str, &str) -> T) -> Option<T> {
        let state = &self.phone_link.as_ref()?.ready;
        state.has_changed().ok()?;
        let current = state.borrow();
        let endpoint = current.as_ref()?;
        Some(issue(&self.handle(), &endpoint.app, &endpoint.gateway))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn phone_roster_hints_keep_the_last_change_across_other_events() {
        use futures_util::FutureExt;
        let (tx, rx) = tokio::sync::watch::channel(0);
        let mut hints = PhoneRosterHints::new(rx);
        assert!(hints.changed().now_or_never().is_none());
        tx.send(1).unwrap();
        assert_eq!(hints.changed().now_or_never(), Some(true));
        tx.send(2).unwrap();
        // A message or remark can win the select after observing the roster.
        assert!(hints.changed().now_or_never().is_none());
        tokio::time::advance(Duration::from_millis(3999)).await;
        assert!(hints.changed().now_or_never().is_none());
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(hints.changed().now_or_never(), Some(true));

        for update in 3..=102 {
            tx.send(update).unwrap();
            assert!(hints.changed().now_or_never().is_none());
            tokio::time::advance(Duration::from_millis(40)).await;
        }
        assert_eq!(hints.changed().now_or_never(), Some(true));
        assert_eq!(*hints.changes.borrow(), 102);
        tokio::time::advance(Duration::from_secs(30)).await;
        assert!(hints.changed().now_or_never().is_none());
        tx.send(103).unwrap();
        assert_eq!(hints.changed().now_or_never(), Some(true));
        tx.send(104).unwrap();
        assert!(hints.changed().now_or_never().is_none());
        drop(tx);
        assert!(!hints.changed().await);
    }

    #[test]
    fn exact_pwa_origins_select_one_header_and_reject_ambiguous_configuration() {
        for invalid in [
            "",
            "https://a.test,",
            "http://a.test",
            "https://a.test/",
            "https://a.test:443",
            "https://a.test,https://a.test",
            "https://*.test",
            "https://user@a.test",
            "https://a.test/path",
        ] {
            assert!(invalid.parse::<PwaOrigins>().is_err(), "{invalid}");
        }
        let nine = (0..9)
            .map(|index| format!("https://{index}.test"))
            .collect::<Vec<_>>();
        assert!(nine[..8].join(",").parse::<PwaOrigins>().is_ok());
        assert!(nine.join(",").parse::<PwaOrigins>().is_err());
        assert!(
            format!("https://{}.test", "a".repeat(2048))
                .parse::<PwaOrigins>()
                .is_err()
        );
        let allowed: PwaOrigins = "https://a.test,https://b.test:8443".parse().unwrap();
        let mut headers = HeaderMap::new();
        assert_eq!(allowed.select(&headers).unwrap(), None);
        for candidate in ["https://a.test", "https://b.test:8443"] {
            let value = HeaderValue::from_static(candidate);
            headers.insert(header::ORIGIN, value.clone());
            assert_eq!(allowed.select(&headers).unwrap(), Some(value));
        }
        headers.append(header::ORIGIN, HeaderValue::from_static("https://a.test"));
        assert_eq!(allowed.select(&headers), Err(StatusCode::FORBIDDEN));
        headers.insert(header::ORIGIN, HeaderValue::from_static("https://b.test"));
        assert_eq!(allowed.select(&headers), Err(StatusCode::FORBIDDEN));
    }

    #[test]
    fn phone_upgrade_requires_exact_origin_protocol_and_bounded_proof() {
        use base64::Engine;
        let origin = HeaderValue::from_static("https://chat.test");
        let mut headers = HeaderMap::new();
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"proof":true}"#);
        headers.insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            format!("mt-wake-v1, {encoded}").parse().unwrap(),
        );
        assert_eq!(
            event_proof::<serde_json::Value>(&headers, &origin),
            Err(StatusCode::FORBIDDEN)
        );
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://chat.test.invalid"),
        );
        assert_eq!(
            event_proof::<serde_json::Value>(&headers, &origin),
            Err(StatusCode::FORBIDDEN)
        );
        headers.insert(header::ORIGIN, origin.clone());
        assert_eq!(
            event_proof::<serde_json::Value>(&headers, &origin).unwrap()["proof"],
            true
        );
        for bad in [
            format!("other, {encoded}"),
            format!("mt-wake-v1, {encoded}, extra"),
            format!("mt-wake-v1, {}", "a".repeat(4097)),
        ] {
            headers.insert(header::SEC_WEBSOCKET_PROTOCOL, bad.parse().unwrap());
            assert_eq!(
                event_proof::<serde_json::Value>(&headers, &origin),
                Err(StatusCode::BAD_REQUEST)
            );
        }
    }

    #[test]
    fn submission_failure_keeps_authorization_route_and_timeout_distinct() {
        use crate::node::NodeError;
        assert_eq!(submission_status(None).0, StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(
            submission_status(Some(&NodeError::Authorization("denied".into()))).0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            submission_status(Some(&NodeError::UnknownPeer("offline".into()))).0,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn phone_gateway_follows_desktop_installation_and_shutdown() {
        let root = tempfile::tempdir().unwrap();
        let mut runtime = NodeRuntime::start(
            root.path(),
            "owner",
            "Desktop",
            "test password",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (installed, ready) = tokio::sync::watch::channel(false);
        let app = "https://app.example,https://preview.example";
        assert!(
            runtime
                .attach_phone_gateway(root.path(), "http://pc.local", app, port, ready.clone())
                .is_err()
        );
        runtime
            .attach_phone_gateway(root.path(), "https://pc.local", app, port, ready)
            .unwrap();
        assert!(runtime.phone_gateway_origin().is_none());
        assert!(runtime.phone_invitation().is_none());
        assert!(runtime.phone_gateway_root().is_none());
        assert_eq!(
            runtime.phone_gateway_configuration(),
            Some(("https://pc.local", app))
        );
        let mut listener = runtime.phone_link.as_ref().unwrap().ready.clone();
        installed.send(true).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(20), listener.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            runtime.phone_gateway_origin().as_deref(),
            Some("https://pc.local")
        );
        assert!(runtime.phone_gateway_root().is_none());
        let url = url::Url::parse(&runtime.phone_invitation().unwrap()).unwrap();
        assert_eq!(url.host_str(), Some("app.example"));
        assert_eq!(url.path(), "/mesh-talk/pwa/");
        assert!(url.query().is_none());
        let parts: Vec<_> = url
            .fragment()
            .unwrap()
            .strip_prefix("link=")
            .unwrap()
            .splitn(5, '.')
            .collect();
        assert_eq!(parts[0].len(), 32);
        assert_eq!(
            parts[1],
            hex::encode(
                runtime
                    .handle()
                    .signed_announce("Desktop", 0)
                    .account_cert
                    .unwrap()
                    .account_ed25519_pub
            )
        );
        assert_eq!(parts[4], "https://pc.local");
        let address = (std::net::Ipv4Addr::LOCALHOST, port);
        tokio::net::TcpStream::connect(address).await.unwrap();
        runtime.stop_linking();
        assert_ne!(url.as_str(), runtime.phone_invitation().unwrap());
        runtime.stop().await;
        assert!(listener.has_changed().is_err());
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
    }
}
