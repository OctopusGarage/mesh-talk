//! Pinned public mailbox HTTPS requests shared by devices and office bridges.
//! There is no worker or retry loop here. Dropping an operation cancels its I/O.
use crate::{
    browser_gateway::https_origin,
    eventlog::Event,
    identity::{
        account::DeviceCertificate,
        device::{DeviceIdentity, PublicIdentity},
    },
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use bincode::Options;
use futures_util::StreamExt;
use std::sync::{Arc, Mutex};
use tokio::{
    net::TcpStream,
    time::{Instant, timeout},
};
use tokio_rustls::rustls::{ClientConfig, RootCertStore, crypto::ring, pki_types::CertificateDer};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

use mesh_talk_protocol::mailbox::{
    RelayMailbox,
    browser::{
        browser_mail_page_allows, browser_mail_page_max_rows, office_request_text,
        reuse_public_receipt, verify_custody_signature, verify_envelope,
    },
};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io, time::Duration};

const PROTOCOL: &str = "mt-mail-v2";

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub const IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CURSOR: i64 = (1 << 53) - 1;
pub const MAX_RESPONSE: usize = 144 * 1024;
#[derive(Deserialize)]
pub struct MailPage {
    pub items: Vec<MailItem>,
    pub more: bool,
}

#[derive(Deserialize)]
pub struct MailItem {
    pub id: String,
    pub cursor: i64,
    pub event: String,
    pub expires: Option<i64>,
    pub signature: Option<String>,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Only a completed deposit can report terminal expiry or eviction. A
/// challenge refusal or transport error must never advance the export cursor.
#[derive(Debug)]
pub struct DepositGone;
impl std::fmt::Display for DepositGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("office no longer accepts this envelope")
    }
}
impl std::error::Error for DepositGone {}

pub fn action_status(action: &str, status: u16) -> io::Result<()> {
    if action == "deposit" && status == 410 {
        return Err(io::Error::other(DepositGone));
    }
    reply_status(status)
}

pub fn reply_status(status: u16) -> io::Result<()> {
    match status {
        200..=299 => Ok(()),
        _ => Err(rejected_response(status)),
    }
}

// A failed WebSocket upgrade can carry even a 2xx HTTP response.
fn rejected_response(status: u16) -> io::Error {
    match status {
        403 => io::ErrorKind::PermissionDenied.into(),
        _ => io::ErrorKind::ConnectionRefused.into(),
    }
}

#[test]
fn only_a_forbidden_response_is_an_office_permission_denial() {
    assert!(reply_status(200).is_ok());
    for status in [200, 401, 403, 429, 503] {
        let expected = if status == 403 {
            io::ErrorKind::PermissionDenied
        } else {
            io::ErrorKind::ConnectionRefused
        };
        assert_eq!(rejected_response(status).kind(), expected);
        if status != 200 {
            assert_eq!(reply_status(status).unwrap_err().kind(), expected);
        }
    }
}

pub fn fixed_hex<const N: usize>(value: &str) -> io::Result<[u8; N]> {
    let mut result = [0; N];
    if value.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(invalid("expected a lowercase office identifier"));
    }
    hex::decode_to_slice(value, &mut result).map_err(|_| invalid("invalid office identifier"))?;
    Ok(result)
}

type Authority<'a> = &'a (dyn Fn() -> io::Result<()> + Sync);

struct Signer<'a> {
    device: &'a DeviceIdentity,
    account: &'a str,
    certificate: Option<&'a DeviceCertificate>,
    recipient: Option<&'a str>,
    authorize: Authority<'a>,
}

pub struct MailboxHttp {
    url: url::Url,
    key: [u8; 32],
    client: reqwest::Client,
    socket_tls: Connector,
    proxy: Option<std::net::SocketAddrV4>,
    // Only this pinned client's existing retry owners observe the pause.
    // No sleeping task, shared global state or lock across network I/O.
    unavailable_until: Mutex<Option<Instant>>,
}

// Only the configured office authority is visible before the TLS handshake.
// Bound the response and charge setup against the same deadline as the upgrade.
async fn office_proxy_stream(
    proxy: std::net::SocketAddrV4,
    url: &url::Url,
) -> io::Result<TcpStream> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let host = url
        .host_str()
        .ok_or_else(|| invalid("missing office host"))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| invalid("missing office port"))?;
    let mut stream = TcpStream::connect(proxy).await?;
    stream.set_nodelay(true)?;
    let request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut headers = [0u8; 4096];
    let mut used = 0;
    while used < headers.len() {
        let n = stream.read(&mut headers[used..]).await?;
        if n == 0 {
            break;
        }
        used += n;
        let reply = &headers[..used];
        if reply.ends_with(b"\r\n\r\n") {
            if matches!(reply.get(..12), Some(b"HTTP/1.1 200" | b"HTTP/1.0 200"))
                && matches!(reply.get(12), Some(b' ' | b'\r'))
            {
                return Ok(stream);
            }
            break;
        }
    }
    Err(invalid("office proxy refused connection"))
}

impl MailboxHttp {
    pub fn new(origin: &str, key: [u8; 32], ca_der: Option<&[u8]>) -> io::Result<Self> {
        Self::with_loopback_proxy(origin, key, ca_der, None)
    }

    pub fn with_loopback_proxy(
        origin: &str,
        key: [u8; 32],
        ca_der: Option<&[u8]>,
        port: Option<std::num::NonZeroU16>,
    ) -> io::Result<Self> {
        let proxy =
            port.map(|port| std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port.get()));
        let url = https_origin(origin).map_err(|_| invalid("expected bare office HTTPS origin"))?;
        let mut client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(IO_TIMEOUT);
        if let Some(addr) = proxy {
            client = client
                .proxy(reqwest::Proxy::https(format!("http://{addr}")).map_err(io::Error::other)?);
        }
        if let Some(der) = ca_der {
            client = client
                .tls_certs_only([reqwest::Certificate::from_der(der).map_err(io::Error::other)?]);
        }
        let mut roots = RootCertStore::empty();
        if let Some(bytes) = ca_der {
            roots
                .add(CertificateDer::from(bytes.to_vec()))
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
        Ok(Self {
            socket_tls,
            proxy,
            url,
            key,
            client: client.build().map_err(io::Error::other)?,
            unavailable_until: Mutex::new(None),
        })
    }

    fn check_available(&self) -> io::Result<()> {
        if self
            .unavailable_until
            .lock()
            .expect("office retry")
            .is_some_and(|at| Instant::now() < at)
        {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
        Ok(())
    }

    fn observe_unavailable(&self, status: u16, headers: &reqwest::header::HeaderMap) {
        if status == 503
            && headers
                .get("mesh-talk-unavailable")
                .is_some_and(|v| v == "storage-quota")
            && let Some(seconds) = headers
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .filter(|s| {
                    s.len() <= 3 && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
                })
                .and_then(|s| s.parse::<u64>().ok())
        {
            let until = Instant::now() + Duration::from_secs(seconds.min(300));
            *self.unavailable_until.lock().expect("office retry") = Some(until);
        }
    }

    pub async fn bridge_socket(&self, body: &Value) -> io::Result<Socket> {
        self.upgrade("/v1/wake", body).await
    }

    async fn upgrade(&self, path: &str, body: &Value) -> io::Result<Socket> {
        self.check_available()?;
        let mut url = self.url.join(path).map_err(io::Error::other)?;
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
        let (socket, response) = timeout(IO_TIMEOUT, async {
            let tls = Some(self.socket_tls.clone());
            if let Some(proxy) = self.proxy {
                let stream = office_proxy_stream(proxy, &self.url).await?;
                tokio_tungstenite::client_async_tls_with_config(request, stream, Some(config), tls)
                    .await
            } else {
                connect_async_tls_with_config(request, Some(config), true, tls).await
            }
        })
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
        .map_err(|error| match error {
            tokio_tungstenite::tungstenite::Error::Http(response) => {
                let status = response.status().as_u16();
                self.observe_unavailable(status, response.headers());
                rejected_response(status)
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

    pub async fn post(&self, action: &'static str, body: &Value) -> io::Result<Value> {
        self.check_available()?;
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
        self.observe_unavailable(response.status().as_u16(), response.headers());
        action_status(action, response.status().as_u16())?;
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(io::Error::other)? {
            if chunk.len() > MAX_RESPONSE - data.len() {
                return Err(invalid("office reply exceeds limit"));
            }
            data.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&data).map_err(|_| invalid("invalid office reply"))
    }

    fn verify_identity(&self, challenge: &str, identity: &Value) -> io::Result<()> {
        let signature = identity["signature"]
            .as_str()
            .ok_or(invalid("missing office identity proof"))?;
        let text = format!("mesh-talk-public-office-identity-v1\n{challenge}");
        if !DeviceIdentity::verify(&self.key, text.as_bytes(), &fixed_hex(signature)?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    pub async fn bridge_proof(
        &self,
        device: &DeviceIdentity,
        account: &str,
        mailbox: &str,
        action: &str,
        payload: &str,
    ) -> io::Result<Value> {
        self.bridge_session_proof(device, account, mailbox, action, payload, async |_| {
            Ok(None)
        })
        .await
        .map(|(proof, _)| proof)
    }

    /// An existing authenticated inventory connection can return a fresh
    /// office signature and one-use challenge together. None means no frame
    /// was submitted. Never repeat an ambiguous request on another transport.
    pub async fn bridge_session_proof(
        &self,
        device: &DeviceIdentity,
        account: &str,
        mailbox: &str,
        action: &str,
        payload: &str,
        session: impl AsyncFnOnce(Value) -> io::Result<Option<Value>>,
    ) -> io::Result<(Value, bool)> {
        self.proof(
            Signer {
                device,
                account,
                certificate: None,
                recipient: None,
                authorize: &|| Ok(()),
            },
            mailbox,
            action,
            payload,
            session,
        )
        .await
    }

    async fn proof(
        &self,
        signer: Signer<'_>,
        mailbox: &str,
        action: &str,
        payload: &str,
        session: impl AsyncFnOnce(Value) -> io::Result<Option<Value>>,
    ) -> io::Result<(Value, bool)> {
        let Signer {
            device,
            account,
            certificate,
            recipient,
            authorize,
        } = signer;
        authorize()?;
        let device_key = hex::encode(device.public().ed25519_pub);
        self.check_available()?;
        let mut body = json!({"account":account,"device":device_key,"mailbox":mailbox});
        if let Some(cert) = certificate {
            body["certificate"] = json!(hex::encode(cert.signature));
        }
        let mut client = [0u8; 32];
        OsRng.fill_bytes(&mut client);
        let client = hex::encode(client);
        let mut request = body.clone();
        request["client"] = json!(client);
        let challenge = if let Some(reply) = session(request).await? {
            self.verify_identity(&client, &reply)?;
            reply
        } else {
            let identity = self.post("identity", &json!({"client":client})).await?;
            self.verify_identity(&client, &identity)?;
            authorize()?;
            self.post("challenge", &body).await?
        };
        authorize()?;
        let nonce = challenge["nonce"]
            .as_str()
            .ok_or(invalid("missing office nonce"))?;
        fixed_hex::<32>(nonce)?;
        body["nonce"] = json!(nonce);
        let addressed;
        let payload = if let Some(to) = recipient
            && action == "deposit"
            && challenge["direct"] == 1
            && challenge["accountAccess"] == true
        {
            body["to"] = json!(to);
            addressed = format!("direct-v1:{to}:{payload}");
            &addressed
        } else {
            payload
        };
        let signed = office_request_text(action, account, &device_key, mailbox, nonce, payload);
        body["signature"] = json!(hex::encode(device.sign(signed.as_bytes())));
        Ok((body, challenge["socketProof"] == 1))
    }

    pub fn verify_receipt(
        &self,
        account: &str,
        mailbox: &str,
        id: &[u8; 32],
        receipt: &Value,
    ) -> io::Result<i64> {
        let receipt_id = receipt["id"]
            .as_str()
            .ok_or(invalid("missing custody id"))?;
        let cursor = receipt["cursor"]
            .as_i64()
            .ok_or(invalid("invalid custody cursor"))?;
        let expires = receipt["expires"]
            .as_i64()
            .ok_or(invalid("invalid custody expiry"))?;
        let signature = receipt["signature"]
            .as_str()
            .ok_or(invalid("missing custody signature"))?;
        if &fixed_hex::<32>(receipt_id)? != id
            || !verify_custody_signature(
                &self.key,
                &fixed_hex::<64>(signature)?,
                account,
                mailbox,
                receipt_id,
                cursor,
                expires,
            )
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
        Ok(expires)
    }
}

impl MailPage {
    pub fn decode(value: Value) -> io::Result<Self> {
        let page: Self =
            serde_json::from_value(value).map_err(|_| invalid("invalid upstream page"))?;
        if page.items.len() > browser_mail_page_max_rows() as usize
            || (page.items.is_empty() && page.more)
        {
            return Err(invalid("invalid upstream page bounds"));
        }
        Ok(page)
    }

    pub fn visit(
        self,
        mailbox: &[u8; 32],
        mut cursor: i64,
        mut commit: impl FnMut(&Event, i64, &MailItem) -> io::Result<bool>,
    ) -> io::Result<i64> {
        if !(0..=MAX_CURSOR).contains(&cursor) {
            return Err(invalid("invalid mailbox cursor"));
        }
        let mut bytes = 0;
        for (index, item) in self.items.into_iter().enumerate() {
            if item.cursor <= cursor || item.cursor > MAX_CURSOR || item.event.len() > 131_038 {
                return Err(invalid("invalid upstream mailbox item"));
            }
            let wire =
                hex::decode(&item.event).map_err(|_| invalid("invalid upstream envelope"))?;
            let size = wire.len() as u32;
            if !browser_mail_page_allows(index as u32, bytes, size)
                || wire.get(..32) != Some(fixed_hex::<32>(&item.id)?.as_slice())
                || !verify_envelope(&wire, mailbox)
            {
                return Err(invalid("invalid upstream mailbox envelope"));
            }
            let event: Event = bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .reject_trailing_bytes()
                .deserialize(&wire)
                .map_err(|_| invalid("invalid upstream event"))?;

            if !commit(&event, cursor, &item)? {
                break;
            }
            cursor = item.cursor;
            bytes += size;
        }
        Ok(cursor)
    }
}

/// One certified account device and one pairwise mailbox. The caller owns
/// authorization lifetime and checkpoints, independently of bridge ingress.
pub struct DeviceMailbox<'a> {
    http: &'a MailboxHttp,
    authorize: Authority<'a>,
    device: &'a DeviceIdentity,
    certificate: DeviceCertificate,
    mailbox: RelayMailbox,
    peer: [u8; 32],
    recipient: Option<String>,
    account: String,
    id: String,
}

impl MailboxHttp {
    pub fn device_mailbox<'a>(
        &'a self,
        device: &'a DeviceIdentity,
        certificate: DeviceCertificate,
        peer: &PublicIdentity,
    ) -> io::Result<DeviceMailbox<'a>> {
        if !certificate.verify_for_device(&device.public().ed25519_pub) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mailbox =
            RelayMailbox::federated(device, peer).map_err(|_| invalid("invalid mailbox peer"))?;
        Ok(DeviceMailbox {
            http: self,
            authorize: &|| Ok(()),
            device,
            account: hex::encode(certificate.account_ed25519_pub),
            id: hex::encode(mailbox.id().as_bytes()),
            peer: peer.ed25519_pub,
            recipient: None,
            certificate,
            mailbox,
        })
    }
}

impl<'a> DeviceMailbox<'a> {
    /// Use only a verified account binding for this exact peer. Old offices
    /// continue to receive the original, unaddressed deposit proof.
    pub(crate) fn addressed_to(mut self, account: Option<&str>) -> Self {
        if let Some(id) = account.filter(|id| fixed_hex::<16>(id).is_ok()) {
            self.recipient = Some(format!("{id}{}", hex::encode(self.peer)));
        }
        self
    }

    pub fn authorized_by(mut self, authorize: Authority<'a>) -> Self {
        self.authorize = authorize;
        self
    }
    async fn request(
        &self,
        action: &'static str,
        payload: &str,
        field: &str,
        value: Value,
    ) -> io::Result<Value> {
        let (mut body, _) = self
            .http
            .proof(
                Signer {
                    device: self.device,
                    account: &self.account,
                    certificate: Some(&self.certificate),
                    recipient: self.recipient.as_deref(),
                    authorize: self.authorize,
                },
                &self.id,
                action,
                payload,
                async |_| Ok(None),
            )
            .await?;
        body[field] = value;
        let reply = self.http.post(action, &body).await?;
        (self.authorize)()?;
        Ok(reply)
    }

    /// Each extra mailbox consumes an independent, single-use challenge.
    /// Return original indices in wire order so a denied mailbox cannot
    /// displace a sibling's change notification. Never retry a failed upgrade
    /// using the same proofs.
    pub async fn subscribe_available(
        &self,
        extra: &[DeviceMailbox<'_>],
    ) -> io::Result<(Socket, Vec<usize>)> {
        if extra.len() > 2
            || extra.iter().any(|m| {
                !std::ptr::eq(m.http, self.http)
                    || m.certificate != self.certificate
                    || m.id == self.id
            })
            || (extra.len() == 2 && extra[0].id == extra[1].id)
        {
            return Err(invalid("invalid desktop subscription"));
        }
        let mut slots = Vec::new();
        let mut proofs = Vec::new();
        for (index, mailbox) in std::iter::once(self).chain(extra).enumerate() {
            match mailbox.event_proof().await {
                Ok(proof) => {
                    slots.push(index);
                    proofs.push(proof);
                }
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => continue,
                Err(error) => return Err(error),
            }
        }
        let mut proofs = proofs.into_iter();
        let mut proof = proofs.next().ok_or(io::ErrorKind::PermissionDenied)?;
        if proofs.len() > 0 {
            proof["also"] = Value::Array(proofs.collect());
        }
        (self.authorize)()?;
        for mailbox in extra {
            (mailbox.authorize)()?;
        }
        let mut socket = self.http.upgrade("/v1/device-events", &proof).await?;
        let ready = timeout(IO_TIMEOUT, socket.next())
            .await
            .map_err(|_| io::ErrorKind::TimedOut)?;
        if !matches!(ready,Some(Ok(Message::Text(t))) if t=="heartbeat-v1") {
            return Err(invalid("missing office heartbeat"));
        }
        Ok((socket, slots))
    }

    async fn event_proof(&self) -> io::Result<Value> {
        const SUBSCRIBE: &str = r#"{"subscribe":true}"#;
        let (mut proof, _) = self
            .http
            .proof(
                Signer {
                    device: self.device,
                    account: &self.account,
                    certificate: Some(&self.certificate),
                    recipient: self.recipient.as_deref(),
                    authorize: self.authorize,
                },
                &self.id,
                "events",
                &hex::encode(Sha256::digest(SUBSCRIBE.as_bytes())),
                async |_| Ok(None),
            )
            .await?;
        proof["packet"] = json!(SUBSCRIBE);
        Ok(proof)
    }

    /// Re-wrapping the same signed event produces the same custody identifier.
    /// Return the verified retention deadline, never a recipient acknowledgement.
    pub async fn deposit(&self, event: &Event) -> io::Result<i64> {
        if event.author.ed25519_pub() != &self.device.public().ed25519_pub {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let outer = self
            .mailbox
            .wrap(event)
            .map_err(|_| invalid("invalid device event"))?;
        let wire = bincode::serialize(&outer).map_err(io::Error::other)?;
        let digest = hex::encode(Sha256::digest(&wire));
        let receipt = self
            .request("deposit", &digest, "event", json!(hex::encode(wire)))
            .await?;
        self.http
            .verify_receipt(&self.account, &self.id, outer.id.as_bytes(), &receipt)
    }

    /// Process at most one bounded page. The returned cursor is a candidate.
    /// A consumer must commit all accepted events before checkpointing it.
    pub async fn read(
        &self,
        after: i64,
        mut commit: impl FnMut(Event, i64, i64) -> io::Result<()>,
    ) -> io::Result<(i64, bool)> {
        if !(0..=MAX_CURSOR).contains(&after) {
            return Err(invalid("invalid mailbox cursor"));
        }
        let reply = self
            .request("read", &format!("page-v1:{after}"), "after", json!(after))
            .await?;
        let page = MailPage::decode(reply)?;
        let more = page.more;
        let cursor = page.visit(
            self.mailbox.id().as_bytes(),
            after,
            |outer, previous, item| {
                (self.authorize)()?;
                let inner = self
                    .mailbox
                    .open(outer)
                    .map_err(|_| invalid("invalid device envelope"))?;
                commit(inner, previous, item.cursor)?;
                Ok(true)
            },
        )?;
        Ok((cursor, more))
    }
}
