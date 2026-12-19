//! Exchange custody with a pinned public office.
#[path = "office_upstream/account.rs"]
mod account;
#[path = "office_upstream/socket.rs"]
mod socket;

use self::socket::{AccountSocket, MailSocket};
use super::office_http::Office;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use bincode::Options;
use futures_util::{SinkExt, StreamExt};
use mesh_talk_core::{
    browser_gateway::https_origin,
    eventlog::{ConversationId, Event},
    identity::device::DeviceIdentity,
    postoffice::{IndexedPostOffice, office_ingress::OfficeIngress},
};
use mesh_talk_protocol::mailbox::{
    RelayMailbox,
    browser::{
        browser_mail_page_allows, browser_mail_page_max_rows, custody_text, office_request_text,
        reuse_public_receipt, verify_envelope,
    },
};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::watch,
    time::{Instant, sleep_until, timeout},
};
use tokio_rustls::rustls::{ClientConfig, RootCertStore, crypto::ring, pki_types::CertificateDer};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

const PROTOCOL: &str = "mt-mail-v2";
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CURSOR: i64 = (1 << 53) - 1;
const MAX_RESPONSE: usize = 144 * 1024;
const DISCOVER: &str = r#"{"discover":true}"#;
const SUBSCRIBE: &str = r#"{"subscribe":true}"#;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    url: String,
    key: String,
    account: String,
    mailbox: Option<String>,
    #[serde(default)]
    discover: bool,
    ca_der: Option<PathBuf>,
    #[serde(default)]
    publish: bool,
    start_on_phone: Option<String>,
}

#[derive(Clone)]
struct PhoneGate {
    key: String,
    phone: [u8; 32],
    office: Arc<Office>,
}

pub(super) enum OfficeConnector {
    Mailbox(OfficeUpstream),
    Account(account::AccountUpstream),
}

struct Remote {
    url: url::Url,
    key: [u8; 32],
    account: String,
    account_id: [u8; 32],
    device: DeviceIdentity,
    device_key: String,
    client: reqwest::Client,
    socket_tls: Connector,
    admission: Option<tokio::sync::Mutex<Instant>>,
    account_socket: AccountSocket,
}

pub(super) struct OfficeUpstream {
    remote: Arc<Remote>,
    mailbox: String,
    mailbox_id: [u8; 32],
    store: IndexedPostOffice,
    progress: OfficeIngress,
    publish: bool,
    gate: Option<PhoneGate>,
    account_office: Option<Arc<Office>>,
}

#[derive(Deserialize)]
struct MailPage {
    items: Vec<MailItem>,
    more: bool,
}

#[derive(Deserialize)]
struct MailItem {
    id: String,
    cursor: i64,
    event: String,
}

async fn stopped(receiver: &mut watch::Receiver<bool>) {
    let _ = receiver.wait_for(|stop| *stop).await;
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn reply_status(status: u16) -> io::Result<()> {
    match status {
        200..=299 => Ok(()),
        403 => Err(io::ErrorKind::PermissionDenied.into()),
        _ => Err(io::ErrorKind::ConnectionRefused.into()),
    }
}

fn fixed_hex<const N: usize>(value: &str) -> io::Result<[u8; N]> {
    let mut result = [0; N];
    if value.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(invalid("expected a lowercase office identifier"));
    }
    hex::decode_to_slice(value, &mut result).map_err(|_| invalid("invalid office identifier"))?;
    Ok(result)
}

fn read_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("office upstream settings require a regular file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("office upstream settings exceed limit"));
    }
    Ok(bytes)
}

impl OfficeConnector {
    pub(super) fn open(
        path: &Path,
        device: DeviceIdentity,
        store: IndexedPostOffice,
        local_office: Option<Arc<Office>>,
    ) -> io::Result<Self> {
        let data = read_file(path, 4096)?;
        let settings: Settings = serde_json::from_slice(&data)
            .map_err(|_| invalid("invalid office upstream settings"))?;
        let url =
            https_origin(&settings.url).map_err(|_| invalid("invalid office upstream origin"))?;
        let key = fixed_hex(&settings.key)?;
        let account = fixed_hex(&settings.account)?;
        if settings.discover == settings.mailbox.is_some() {
            return Err(invalid("select discovery or an exact upstream mailbox"));
        }
        let device_key = hex::encode(device.public().ed25519_pub);
        let mut client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(IO_TIMEOUT);
        let mut roots = RootCertStore::empty();
        if let Some(path) = settings.ca_der {
            let bytes = read_file(&path, 16 * 1024)?;
            let certificate = reqwest::Certificate::from_der(&bytes).map_err(io::Error::other)?;
            client = client.tls_certs_only([certificate]);
            roots
                .add(CertificateDer::from(bytes))
                .map_err(io::Error::other)?;
        } else {
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        }
        // The relay's HTTP stack can enable multiple rustls providers.
        let config = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let socket_tls = Connector::Rustls(Arc::new(config));
        let client = client.build().map_err(io::Error::other)?;
        let remote = Arc::new(Remote {
            url,
            key,
            account: settings.account,
            account_id: account,
            device,
            device_key,
            client,
            socket_tls,
            account_socket: AccountSocket::default(),
            admission: settings
                .discover
                .then(|| tokio::sync::Mutex::new(Instant::now())),
        });
        let gate = if let Some(phone) = settings.start_on_phone {
            if !settings.publish {
                return Err(invalid("phone activation requires publication"));
            }
            let office = local_office
                .clone()
                .ok_or(invalid("phone activation requires a LAN office"))?;
            let key = fixed_hex(&phone)?;
            Some(PhoneGate {
                key: phone,
                phone: key,
                office,
            })
        } else {
            None
        };
        if let Some(mailbox) = settings.mailbox {
            let mailbox_id = fixed_hex(&mailbox)?;
            if !RelayMailbox::is_federated_id(&ConversationId::new(mailbox_id))
                || mailbox_id == account::CONTROL
            {
                return Err(invalid("office upstream requires a federated mailbox"));
            }
            let route =
                OfficeUpstream::new(remote, store, mailbox_id, settings.publish, gate, None)?;
            route.initialize_export()?;
            return Ok(Self::Mailbox(route));
        }
        let office = local_office.ok_or(invalid("account discovery requires a LAN office"))?;
        account::AccountUpstream::new(remote, store, office, settings.publish, gate)
            .map(Self::Account)
    }

    pub(super) async fn run(self, stop: watch::Receiver<bool>) {
        match self {
            Self::Mailbox(route) => route.run(stop).await,
            Self::Account(account) => account.run(stop).await,
        }
    }
}

impl Remote {
    async fn post(&self, action: &'static str, body: &Value) -> io::Result<Value> {
        let target = self
            .url
            .join(&format!("/v1/{action}"))
            .map_err(io::Error::other)?;
        let mut response = self
            .client
            .post(target)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .map_err(io::Error::other)?;
        reply_status(response.status().as_u16())?;
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(io::Error::other)? {
            if chunk.len() > MAX_RESPONSE - data.len() {
                return Err(invalid("office reply exceeds limit"));
            }
            data.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&data).map_err(|_| invalid("invalid office reply"))
    }

    async fn verify_identity(&self) -> io::Result<()> {
        let mut challenge = [0u8; 32];
        OsRng.fill_bytes(&mut challenge);
        let challenge = hex::encode(challenge);
        let identity = self.post("identity", &json!({"client":challenge})).await?;
        let signature = identity["signature"]
            .as_str()
            .ok_or(invalid("missing office identity proof"))?;
        let text = format!("mesh-talk-public-office-identity-v1\n{challenge}");
        if !DeviceIdentity::verify(&self.key, text.as_bytes(), &fixed_hex(signature)?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    async fn proof(&self, mailbox: &str, action: &str, payload: &str) -> io::Result<Value> {
        if let Some(next) = &self.admission {
            let mut next = next.lock().await;
            sleep_until(*next).await;
            *next = Instant::now() + Duration::from_millis(1100);
        }
        self.verify_identity().await?;
        let mut body = json!({"account":self.account,"device":self.device_key,"mailbox":mailbox});
        let challenge = self.post("challenge", &body).await?;
        let nonce = challenge["nonce"]
            .as_str()
            .ok_or(invalid("missing office nonce"))?;
        fixed_hex::<32>(nonce)?;
        body["nonce"] = json!(nonce);
        let signed = office_request_text(
            action,
            &self.account,
            &self.device_key,
            mailbox,
            nonce,
            payload,
        );
        body["signature"] = json!(hex::encode(self.device.sign(signed.as_bytes())));
        Ok(body)
    }

    async fn subscribe(&self, mailbox: &str, directional: bool) -> io::Result<Socket> {
        let payload = hex::encode(Sha256::digest(SUBSCRIBE.as_bytes()));
        let mut body = self.proof(mailbox, "presence-bridge", &payload).await?;
        body["packet"] = json!(SUBSCRIBE);
        if directional {
            body["directional"] = json!(true);
        }
        let mut url = self.url.join("/v1/wake").map_err(io::Error::other)?;
        url.set_scheme("wss")
            .map_err(|_| invalid("invalid office socket origin"))?;
        let mut request = url
            .as_str()
            .into_client_request()
            .map_err(io::Error::other)?;
        let protocols = format!("{PROTOCOL}, {}", URL_SAFE_NO_PAD.encode(body.to_string()));
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            protocols.parse().map_err(io::Error::other)?,
        );
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_RESPONSE))
            .max_frame_size(Some(MAX_RESPONSE));
        let (socket, response) = timeout(
            IO_TIMEOUT,
            connect_async_tls_with_config(
                request,
                Some(config),
                true,
                Some(self.socket_tls.clone()),
            ),
        )
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
        .map_err(|error| match error {
            tokio_tungstenite::tungstenite::Error::Http(response)
                if response.status().as_u16() == 403 =>
            {
                io::Error::from(io::ErrorKind::PermissionDenied)
            }
            _ => io::Error::from(io::ErrorKind::ConnectionRefused),
        })?;
        if response
            .headers()
            .get("Sec-WebSocket-Protocol")
            .and_then(|v| v.to_str().ok())
            != Some(PROTOCOL)
        {
            return Err(invalid("office did not accept mailbox protocol"));
        }
        Ok(socket)
    }

    async fn signed_request(
        &self,
        mailbox: &str,
        action: &'static str,
        payload: &str,
        (field, value): (&str, Value),
        active: &mut Option<MailSocket>,
        authorize: impl Fn() -> io::Result<()> + Sync,
    ) -> io::Result<Value> {
        authorize()?;
        let mut body = self.proof(mailbox, action, payload).await?;
        body[field] = value.clone();
        authorize()?;
        let result = match active {
            Some(socket) => socket.request(action, &body, None).await,
            None => self.account_socket.request(action, &body).await,
        };
        match result {
            Ok(Some(reply)) => return reply.into_value(),
            Ok(None) => {} // The proof has not been submitted.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::TimedOut
                ) =>
            {
                *active = None;
                // The peer may have committed the original envelope. Retry its
                // exact ID over HTTPS with a fresh proof.
                authorize()?;
                body = self.proof(mailbox, action, payload).await?;
                body[field] = value;
            }
            Err(error) => {
                if error.kind() == io::ErrorKind::InvalidData {
                    *active = None;
                }
                return Err(error);
            }
        }
        authorize()?;
        self.post(action, &body).await
    }

    async fn bridge_presence(&self, mailbox: &str, packet: &str) -> io::Result<Value> {
        let payload = hex::encode(Sha256::digest(packet.as_bytes()));
        let mut body = self.proof(mailbox, "presence-bridge", &payload).await?;
        body["packet"] = json!(packet);
        self.post("presence-bridge", &body).await
    }
}

impl OfficeUpstream {
    fn new(
        remote: Arc<Remote>,
        store: IndexedPostOffice,
        mailbox_id: [u8; 32],
        publish: bool,
        gate: Option<PhoneGate>,
        account_office: Option<Arc<Office>>,
    ) -> io::Result<Self> {
        let progress = store
            .office_ingress(remote.key, remote.account_id, mailbox_id)
            .map_err(io::Error::other)?;
        Ok(Self {
            remote,
            mailbox: hex::encode(mailbox_id),
            mailbox_id,
            store,
            progress,
            publish,
            gate,
            account_office,
        })
    }

    fn initialize_export(&self) -> io::Result<()> {
        if let Some(gate) = &self.gate {
            self.progress
                .export_activated(&gate.phone)
                .map_err(io::Error::other)?;
        } else if self.publish {
            self.with_mail_authority(|| self.progress.enable_export().map_err(io::Error::other))?;
        }
        Ok(())
    }

    fn with_mail_authority<T>(&self, operation: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        if let Some(gate) = &self.gate {
            gate.office
                .with_upstream_phone(&self.remote.account, &self.mailbox, &gate.key, || {
                    self.check_mail_authority()?;
                    operation()
                })
        } else if let Some(office) = &self.account_office {
            office.with_upstream_account(&self.remote.account_id, &self.remote.key, operation)
        } else {
            operation()
        }
    }

    fn check_mail_authority(&self) -> io::Result<()> {
        if self.gate.as_ref().is_some_and(|gate| {
            !gate
                .office
                .upstream_phone_allowed(&self.remote.account, &self.mailbox, &gate.key)
        }) || self.account_office.as_ref().is_some_and(|office| {
            !office.upstream_account_allowed(&self.remote.account_id, &self.remote.key)
        }) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    async fn refresh_presence(
        self: &Arc<Self>,
        stop: &mut watch::Receiver<bool>,
    ) -> io::Result<bool> {
        if self.gate.is_none() && self.account_office.is_none() {
            return Ok(true);
        }
        let ready = if let Some(gate) = &self.gate {
            let upstream = Arc::clone(self);
            let phone = gate.phone;
            tokio::task::spawn_blocking(move || {
                upstream.with_mail_authority(|| {
                    upstream
                        .progress
                        .export_activated(&phone)
                        .map_err(io::Error::other)
                })
            })
            .await
            .map_err(io::Error::other)??
        } else {
            true
        };
        let reply = tokio::select! {
            biased;
            _ = stopped(stop) => return Ok(false),
            reply = self.remote.bridge_presence(&self.mailbox, "{}") => reply?,
        };
        let Some(packet) = reply["packet"].as_str() else {
            return Ok(ready);
        };
        let packet = packet.to_owned();
        let accepted = packet.clone();
        let upstream = Arc::clone(self);
        let result = tokio::task::spawn_blocking(move || {
            if let Some(gate) = &upstream.gate {
                return gate.office.activate_upstream_phone(
                    &upstream.remote.account,
                    &upstream.mailbox,
                    &gate.phone,
                    &upstream.progress,
                    &accepted,
                );
            }
            upstream.with_mail_authority(|| {
                Ok(upstream.account_office.as_ref().and_then(|office| {
                    office.forward_upstream_presence(
                        &upstream.remote.account,
                        &upstream.mailbox,
                        &accepted,
                    )
                }))
            })
        })
        .await
        .map_err(io::Error::other)??;
        let Some(result) = result else {
            return Ok(ready);
        };
        let response = json!({"lease":packet,"result":result}).to_string();
        tokio::select! {
            biased;
            _ = stopped(stop) => return Ok(false),
            result = self.remote.bridge_presence(&self.mailbox, &response) => {
                if let Err(error) = result
                    && error.kind() == io::ErrorKind::PermissionDenied
                {
                    return Err(error);
                }
            }
        }
        Ok(true)
    }

    async fn page(&self, cursor: i64, socket: &mut Option<MailSocket>) -> io::Result<MailPage> {
        let page: MailPage = serde_json::from_value(
            self.remote
                .signed_request(
                    &self.mailbox,
                    "read",
                    &format!("page-v1:{cursor}"),
                    ("after", json!(cursor)),
                    socket,
                    || self.check_mail_authority(),
                )
                .await?,
        )
        .map_err(|_| invalid("invalid upstream page"))?;
        if page.items.len() > browser_mail_page_max_rows() as usize
            || (page.items.is_empty() && page.more)
        {
            return Err(invalid("invalid upstream page bounds"));
        }
        Ok(page)
    }

    fn import(
        &self,
        mut cursor: i64,
        page: MailPage,
        stop: watch::Receiver<bool>,
    ) -> io::Result<i64> {
        let mut bytes = 0;
        for (index, item) in page.items.into_iter().enumerate() {
            if *stop.borrow() {
                break;
            }
            if item.cursor <= cursor || item.cursor > MAX_CURSOR || item.event.len() > 131_038 {
                return Err(invalid("invalid upstream mailbox item"));
            }
            let wire = hex::decode(item.event).map_err(|_| invalid("invalid upstream envelope"))?;
            let size = wire.len() as u32;
            if !browser_mail_page_allows(index as u32, bytes, size)
                || wire.get(..32) != Some(fixed_hex::<32>(&item.id)?.as_slice())
                || !verify_envelope(&wire, &self.mailbox_id)
            {
                return Err(invalid("invalid upstream mailbox envelope"));
            }
            let event: Event = bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .reject_trailing_bytes()
                .deserialize(&wire)
                .map_err(|_| invalid("invalid upstream event"))?;
            self.with_mail_authority(|| {
                self.store
                    .import_office_mail(&self.progress, &event, cursor, item.cursor)
                    .map_err(io::Error::other)
            })?;
            cursor = item.cursor;
            bytes += size;
        }
        Ok(cursor)
    }

    async fn import_page(
        self: &Arc<Self>,
        stop: &mut watch::Receiver<bool>,
        socket: &mut Option<MailSocket>,
    ) -> io::Result<bool> {
        let state = self.progress.clone();
        let cursor = tokio::task::spawn_blocking(move || state.cursor())
            .await
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        let page = tokio::select! {
            biased;
            _ = stopped(stop) => return Ok(false),
            page = self.page(cursor, socket) => page?,
        };
        let more = page.more;
        let upstream = Arc::clone(self);
        let receiver = stop.clone();
        // Join any admitted custody work before releasing the relay lease.
        tokio::task::spawn_blocking(move || upstream.import(cursor, page, receiver))
            .await
            .map_err(io::Error::other)??;
        Ok(more && !*stop.borrow())
    }

    async fn catch_up(
        self: &Arc<Self>,
        stop: &mut watch::Receiver<bool>,
        socket: &mut Option<MailSocket>,
    ) -> io::Result<()> {
        while self.import_page(stop, socket).await? {}
        Ok(())
    }

    async fn deposit(
        &self,
        id: &[u8; 32],
        wire: &[u8],
        socket: &mut Option<MailSocket>,
    ) -> io::Result<()> {
        let receipt = self
            .remote
            .signed_request(
                &self.mailbox,
                "deposit",
                &hex::encode(Sha256::digest(wire)),
                ("event", json!(hex::encode(wire))),
                socket,
                || self.check_mail_authority(),
            )
            .await?;
        let receipt_id = receipt["id"]
            .as_str()
            .ok_or(invalid("missing custody id"))?;
        let cursor = receipt["cursor"]
            .as_i64()
            .filter(|value| (1..=MAX_CURSOR).contains(value))
            .ok_or(invalid("invalid custody cursor"))?;
        let expires = receipt["expires"]
            .as_i64()
            .filter(|value| (1..=MAX_CURSOR).contains(value))
            .ok_or(invalid("invalid custody expiry"))?;
        let signature = receipt["signature"]
            .as_str()
            .ok_or(invalid("missing custody signature"))?;
        let signed = custody_text(
            &self.remote.account,
            &self.mailbox,
            receipt_id,
            &cursor.to_string(),
            &expires.to_string(),
        );
        if &fixed_hex::<32>(receipt_id)? != id
            || !DeviceIdentity::verify(&self.remote.key, signed.as_bytes(), &fixed_hex(signature)?)
        {
            return Err(invalid("invalid upstream custody receipt"));
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_millis();
        if !reuse_public_receipt(i64::try_from(now).map_err(io::Error::other)?, expires) {
            return Err(invalid("invalid custody expiry"));
        }
        Ok(())
    }

    async fn export_page(
        self: &Arc<Self>,
        stop: &mut watch::Receiver<bool>,
        socket: &mut Option<MailSocket>,
    ) -> io::Result<bool> {
        let store = self.store.clone();
        let checkpoint = self.progress.clone();
        let mailbox = ConversationId::new(self.mailbox_id);
        let (mut cursor, page) = tokio::task::spawn_blocking(move || {
            let cursor = checkpoint.export_cursor()?;
            Ok::<_, mesh_talk_core::eventlog::LogError>((
                cursor,
                store.browser_mail_page(&mailbox, cursor)?,
            ))
        })
        .await
        .map_err(io::Error::other)?
        .map_err(io::Error::other)?;
        for item in page.items {
            if *stop.borrow() {
                return Ok(false);
            }
            let checkpoint = self.progress.clone();
            let id = item.id;
            let excluded = tokio::task::spawn_blocking(move || checkpoint.export_excluded(&id))
                .await
                .map_err(io::Error::other)?
                .map_err(io::Error::other)?;
            if !excluded {
                self.check_mail_authority()?;
                tokio::select! {
                    biased;
                    _ = stopped(stop) => return Ok(false),
                    result = self.deposit(&item.id, &item.wire, socket) => result?,
                }
            }
            let upstream = Arc::clone(self);
            let next = item.cursor;
            tokio::task::spawn_blocking(move || {
                upstream.with_mail_authority(|| {
                    upstream
                        .progress
                        .advance_export(cursor, next, &id)
                        .map_err(io::Error::other)
                })
            })
            .await
            .map_err(io::Error::other)??;
            cursor = next;
        }
        Ok(page.more)
    }

    async fn session(self: &Arc<Self>, stop: &mut watch::Receiver<bool>) -> io::Result<()> {
        self.check_mail_authority()?;
        let mut changes = self.store.subscribe_changes();
        let subscription = tokio::select! {
            biased;
            _ = stopped(stop) => return Ok(()),
            result = self.remote.subscribe(&self.mailbox, self.gate.is_some()) => result,
        };
        let mut socket = match subscription {
            Ok(socket) => Some(MailSocket::new(socket)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionRefused | io::ErrorKind::TimedOut
                ) =>
            {
                // A proxy can drop WSS while signed HTTPS reads still succeed.
                if self.refresh_presence(stop).await? {
                    self.catch_up(stop, &mut None).await?;
                    if self.publish {
                        while self.export_page(stop, &mut None).await? {}
                    }
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let mut denied = self
            .gate
            .as_ref()
            .map(|gate| gate.office.subscribe_denials());
        let mut armed = self.refresh_presence(stop).await?;
        if armed {
            self.catch_up(stop, &mut socket).await?;
        }
        let mut deadline = Instant::now() + Duration::from_secs(25);
        let mut awaiting_reply = false;
        let mut stopping = stop.clone();
        let mut export_pending = self.publish && armed;
        let mut export_retry = Instant::now();
        loop {
            let Some(active) = socket.as_mut() else {
                return Err(io::ErrorKind::ConnectionReset.into());
            };
            if active.take_activity() {
                deadline = Instant::now() + Duration::from_secs(25);
                awaiting_reply = false;
            }
            let presence = active.take_presence();
            let changed = active.take_changed();
            if presence || changed {
                let was_armed = armed;
                if presence || !armed {
                    armed = self.refresh_presence(stop).await?;
                }
                if armed && (changed || !was_armed) {
                    self.catch_up(stop, &mut socket).await?;
                    export_pending |= self.publish && !was_armed;
                }
                continue;
            }
            tokio::select! {
                biased;
                _ = stopped(&mut stopping) => {
                    let _ = timeout(Duration::from_secs(1), active.stream.close(None)).await;
                    return Ok(());
                }
                _ = sleep_until(deadline) => {
                    if awaiting_reply {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    timeout(IO_TIMEOUT, active.stream.send(Message::Text("ping".into())))
                        .await.map_err(io::Error::other)?.map_err(io::Error::other)?;
                    awaiting_reply = true;
                    deadline = Instant::now() + IO_TIMEOUT;
                }
                _ = async {
                    match &mut denied {
                        Some(receiver) => { let _ = receiver.changed().await; }
                        None => std::future::pending::<()>().await,
                    }
                } => self.check_mail_authority()?,
                message = active.stream.next() => {
                    match message {
                        Some(Ok(Message::Text(message))) if message == "changed" => active.note_change(false),
                        Some(Ok(Message::Text(message))) if message == "presence" => active.note_change(true),
                        Some(Ok(Message::Text(message))) if message == "heartbeat-v1" || message == "pong" => {}
                        Some(Ok(Message::Close(Some(frame)))) if u16::from(frame.code) == 1008 => return Err(io::ErrorKind::PermissionDenied.into()),
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                        _ => return Err(io::ErrorKind::ConnectionReset.into()),
                    }
                    awaiting_reply = false;
                    deadline = Instant::now() + Duration::from_secs(25);
                }
                _ = changes.changed(), if self.publish && armed => {
                    export_pending = true;
                }
                _ = sleep_until(export_retry), if export_pending && !awaiting_reply => {
                    match self.export_page(stop, &mut socket).await {
                        Ok(more) => export_pending = more,
                        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Err(error),
                        Err(_) => export_retry = Instant::now() + Duration::from_secs(5),
                    }
                }
            }
        }
    }

    pub(super) async fn run(self, mut stop: watch::Receiver<bool>) {
        let upstream = Arc::new(self);
        let mut delay = Duration::from_secs(1);
        while !*stop.borrow() {
            match upstream.session(&mut stop).await {
                Ok(()) => return,
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    stopped(&mut stop).await;
                    return;
                }
                Err(_) => {}
            }
            tokio::select! {
                _ = stopped(&mut stop) => return,
                _ = tokio::time::sleep(delay + Duration::from_millis(u64::from(OsRng.next_u32() % 250))) => {}
            }
            delay = (delay * 2).min(Duration::from_secs(60));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_talk_core::{eventlog::EventKind, storage::profile::ProfileStorageLease};

    #[test]
    fn import_only_advances_the_cursor_after_local_custody() {
        let root = tempfile::tempdir().unwrap();
        let settings = root.path().join("upstream.json");
        let sender = DeviceIdentity::generate();
        let receiver = DeviceIdentity::generate();
        let relay = DeviceIdentity::generate();
        let (ed, x) = relay.secret_bytes();
        let mailbox = RelayMailbox::federated(&sender, &receiver.public()).unwrap();
        let packet = |seq| {
            mailbox
                .wrap(&Event::new(
                    &sender,
                    ConversationId::new([3; 32]),
                    seq,
                    vec![],
                    seq,
                    seq,
                    EventKind::Message,
                    vec![7; 128],
                ))
                .unwrap()
        };
        let first = packet(1);
        let second = packet(2);
        fs::write(
            &settings,
            json!({
                "url": "https://office.example/",
                "key": hex::encode([11; 32]),
                "account": hex::encode([12; 32]),
                "mailbox": hex::encode(first.conversation_id.as_bytes()),
                "publish": true,
            })
            .to_string(),
        )
        .unwrap();
        let open = || {
            let store = IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "loopback-test",
                DeviceIdentity::from_secret_bytes(ed, x),
            )
            .unwrap();
            let OfficeConnector::Mailbox(upstream) = OfficeConnector::open(
                &settings,
                DeviceIdentity::from_secret_bytes(ed, x),
                store,
                None,
            )
            .unwrap() else {
                panic!("expected a fixed upstream mailbox")
            };
            upstream
        };
        let make_item = |cursor, event: &Event| MailItem {
            cursor,
            id: event.id.to_hex(),
            event: hex::encode(bincode::serialize(event).unwrap()),
        };
        let (_stop, rx) = watch::channel(false);
        let upstream = open();
        assert_eq!(upstream.progress.cursor().unwrap(), 0);
        let mut malformed = make_item(2, &second);
        malformed.id = "00".repeat(32);
        let first_page = MailPage {
            items: vec![make_item(1, &first), malformed],
            more: false,
        };
        assert!(upstream.import(0, first_page, rx.clone()).is_err());
        assert_eq!(upstream.progress.cursor().unwrap(), 1);
        assert_eq!(
            upstream
                .store
                .browser_mail_page(&first.conversation_id, 0)
                .unwrap()
                .items
                .len(),
            1,
        );
        assert!(
            upstream
                .progress
                .export_excluded(first.id.as_bytes())
                .unwrap()
        );
        let registry = upstream
            .store
            .office_ingress([11; 32], [12; 32], account::CONTROL)
            .unwrap();
        registry
            .reconcile_inventory(&[*first.conversation_id.as_bytes()])
            .unwrap();
        registry.reconcile_inventory(&[]).unwrap();
        registry
            .reconcile_inventory(&[*first.conversation_id.as_bytes()])
            .unwrap();
        assert_eq!(upstream.progress.cursor().unwrap(), 1);
        assert!(
            upstream
                .progress
                .export_excluded(first.id.as_bytes())
                .unwrap()
        );
        drop(registry);
        let stale = MailPage {
            items: vec![make_item(2, &second)],
            more: false,
        };
        assert!(upstream.import(0, stale, rx.clone()).is_err());
        assert!(
            !upstream
                .progress
                .export_excluded(second.id.as_bytes())
                .unwrap()
        );
        assert_eq!(
            upstream
                .store
                .browser_mail_page(&first.conversation_id, 0)
                .unwrap()
                .items
                .len(),
            1
        );
        let gated = upstream
            .store
            .office_ingress([8; 32], [12; 32], *first.conversation_id.as_bytes())
            .unwrap();
        let phone = [21; 32];
        assert!(!gated.export_activated(&phone).unwrap());
        assert!(upstream.progress.activate_export(&phone).is_err());
        gated.activate_export(&phone).unwrap();
        assert!(gated.export_excluded(first.id.as_bytes()).unwrap());
        assert!(gated.export_activated(&[22; 32]).is_err());
        assert!(gated.enable_export().is_err());
        drop(gated);
        drop(upstream);

        let upstream = open();
        let gated = upstream
            .store
            .office_ingress([8; 32], [12; 32], *first.conversation_id.as_bytes())
            .unwrap();
        assert!(gated.export_activated(&phone).unwrap());
        let saved = upstream.progress.cursor().unwrap();
        assert_eq!(saved, 1);
        let retry = MailPage {
            items: vec![make_item(2, &second)],
            more: false,
        };
        assert_eq!(upstream.import(saved, retry, rx).unwrap(), 2);
        let retained = upstream
            .store
            .browser_mail_page(&first.conversation_id, 0)
            .unwrap();
        assert_eq!(retained.items.len(), 2);
        assert_eq!(retained.items[1].id, *second.id.as_bytes());
    }
}
