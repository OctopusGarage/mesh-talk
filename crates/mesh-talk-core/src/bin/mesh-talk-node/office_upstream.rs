//! Exchange custody with a pinned public office.
#[path = "office_upstream/account.rs"]
mod account;
#[path = "office_upstream/socket.rs"]
mod socket;

use self::socket::{AccountSocket, MailSocket};
use super::office_http::Office;
use crate::service_output::live::{Stage, Upstream, count, note};
use futures_util::{SinkExt, StreamExt};
use mesh_talk_core::postoffice::mailbox_http::{
    DepositGone, IO_TIMEOUT, MailPage, MailboxHttp, Socket, action_status, fixed_hex,
};
use mesh_talk_core::{
    eventlog::ConversationId,
    identity::device::DeviceIdentity,
    postoffice::{IndexedPostOffice, office_ingress::OfficeIngress},
};
#[cfg(test)]
use mesh_talk_core::{eventlog::Event, postoffice::mailbox_http::MailItem};
use mesh_talk_protocol::mailbox::RelayMailbox;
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
    sync::watch,
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::tungstenite::Message;
// Two independent services, each with directory, account and transit scopes.
pub(super) const MAX_UPSTREAMS: usize = 6;
const DISCOVER: &str = r#"{"discover":true}"#;
const SUBSCRIBE: &str = r#"{"subscribe":true}"#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    url: String,
    key: String,
    #[serde(default)]
    account: String,
    network: Option<String>,
    mailbox: Option<String>,
    #[serde(default)]
    discover: bool,
    ca_der: Option<PathBuf>,
    loopback_proxy_port: Option<std::num::NonZeroU16>,
    #[serde(default)]
    publish: bool,
    start_on_phone: Option<String>,
    #[serde(default)]
    federate_presence: bool,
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
    http: MailboxHttp,
    key: [u8; 32],
    account: String,
    account_id: [u8; 32],
    transit: bool,
    device: DeviceIdentity,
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

async fn stopped(receiver: &mut watch::Receiver<bool>) {
    let _ = receiver.wait_for(|stop| *stop).await;
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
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
    pub(super) fn open_all(
        paths: &[PathBuf],
        ed: [u8; 32],
        x: [u8; 32],
        store: &IndexedPostOffice,
        local_office: Option<Arc<Office>>,
    ) -> io::Result<Vec<Self>> {
        if paths.len() > MAX_UPSTREAMS {
            return Err(invalid("at most six office upstreams"));
        }
        let mut configs: Vec<(String, Settings)> = Vec::new();
        let own = hex::encode(
            DeviceIdentity::from_secret_bytes(ed, x)
                .public()
                .ed25519_pub,
        );
        for path in paths {
            let mut settings: Settings = serde_json::from_slice(&read_file(path, 4096)?)
                .map_err(|_| invalid("invalid office upstream settings"))?;
            // A transit scope is a separate principal. Its configured pin
            // authorizes only the network inventory, never a local account.
            if let Some(network) = &settings.network {
                if !network.starts_with("4d544e31")
                    || !settings.account.is_empty()
                    || !settings.discover
                    || !settings.publish
                    || settings.mailbox.is_some()
                    || settings.start_on_phone.is_some()
                    || settings.federate_presence
                {
                    return Err(invalid("invalid federation transit scope"));
                }
                settings.account.clone_from(network);
            }
            let origin = mesh_talk_core::browser_gateway::https_origin(&settings.url)
                .map_err(|_| invalid("invalid upstream origin"))?
                .origin()
                .ascii_serialization();
            if settings.key == own {
                return Err(invalid("office cannot connect to itself"));
            }
            for (prior_origin, prior) in &configs {
                // Each discovered account has its own grants, inventory,
                // cursors and socket. Share only the exact pinned service.
                if (prior_origin == &origin || prior.key == settings.key)
                    && (prior_origin != &origin
                        || prior.key != settings.key
                        || !prior.discover
                        || !settings.discover
                        || prior.account == settings.account
                        || prior.ca_der != settings.ca_der
                        || prior.loopback_proxy_port != settings.loopback_proxy_port
                        || (prior.federate_presence && settings.federate_presence))
                {
                    return Err(invalid("duplicate upstream origin or key"));
                }
                // Inventory and checkpoints are keyed by (issuer, account).
                // Each issuer still needs its own explicit LAN trust pin.
                if prior.account == settings.account
                    && (prior.discover != settings.discover
                        || prior.network.is_some() != settings.network.is_some())
                {
                    return Err(invalid(
                        "cannot mix discovery, transit and fixed routes for one account",
                    ));
                }
                if prior.mailbox.is_some()
                    && prior.mailbox == settings.mailbox
                    && prior.account != settings.account
                {
                    return Err(invalid("conflicting upstream mailbox accounts"));
                }
            }
            configs.push((origin, settings));
        }
        let mut connectors = Vec::new();
        for (_, settings) in configs {
            connectors.push(Self::open(
                settings,
                DeviceIdentity::from_secret_bytes(ed, x),
                store.clone(),
                local_office.clone(),
            )?);
        }
        for connector in &connectors {
            if let Self::Mailbox(route) = connector {
                route.initialize_export()?;
            }
        }
        Ok(connectors)
    }

    fn open(
        settings: Settings,
        device: DeviceIdentity,
        store: IndexedPostOffice,
        local_office: Option<Arc<Office>>,
    ) -> io::Result<Self> {
        if settings.federate_presence
            && (!settings.discover || !settings.publish || settings.start_on_phone.is_some())
        {
            return Err(invalid(
                "presence federation requires ungated discovery and publication",
            ));
        }
        let key = fixed_hex(&settings.key)?;
        let account = fixed_hex(&settings.account)?;
        if settings.discover == settings.mailbox.is_some() {
            return Err(invalid("select discovery or an exact upstream mailbox"));
        }
        let ca = settings
            .ca_der
            .as_deref()
            .map(|path| read_file(path, 16 * 1024))
            .transpose()?;
        let http = MailboxHttp::with_loopback_proxy(
            &settings.url,
            key,
            ca.as_deref(),
            settings.loopback_proxy_port,
        )?;
        let remote = Arc::new(Remote {
            http,
            key,
            account: settings.account,
            account_id: account,
            transit: settings.network.is_some(),
            device,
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
            return Ok(Self::Mailbox(route));
        }
        let office = local_office.ok_or(invalid("account discovery requires a LAN office"))?;
        account::AccountUpstream::new(
            remote,
            store,
            office,
            settings.publish,
            gate,
            settings.federate_presence,
        )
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
    async fn proof(&self, mailbox: &str, action: &str, payload: &str) -> io::Result<Value> {
        self.session_proof(mailbox, action, payload)
            .await
            .map(|(proof, _)| proof)
    }

    async fn session_proof(
        &self,
        mailbox: &str,
        action: &str,
        payload: &str,
    ) -> io::Result<(Value, bool)> {
        if let Some(next) = &self.admission {
            let mut next = next.lock().await;
            sleep_until(*next).await;
            *next = Instant::now() + Duration::from_millis(1100);
        }
        count(Upstream::Proof);
        let result = self
            .http
            .bridge_session_proof(
                &self.device,
                &self.account,
                mailbox,
                action,
                payload,
                async |body| self.account_socket.negotiated("challenge", &body).await,
            )
            .await;
        if result.is_ok() {
            match action {
                "read" => count(Upstream::Read),
                "deposit" => count(Upstream::Deposit),
                "presence-bridge" => count(Upstream::Presence),
                _ => {}
            }
        }
        result
    }

    async fn subscribe(
        &self,
        mailbox: &str,
        directional: bool,
        directory: Option<u8>,
    ) -> io::Result<(Socket, bool)> {
        let payload = hex::encode(Sha256::digest(SUBSCRIBE.as_bytes()));
        let (mut body, supports_proofs) = self
            .session_proof(mailbox, "presence-bridge", &payload)
            .await?;
        body["packet"] = json!(SUBSCRIBE);
        if directional {
            body["directional"] = json!(true);
        }
        if let Some(version) = directory {
            body["directoryHints"] = json!(version);
        }
        Ok((self.http.bridge_socket(&body).await?, supports_proofs))
    }

    async fn signed_request(
        &self,
        mailbox: &str,
        action: &'static str,
        payload: &str,
        fields: Value,
        active: &mut Option<MailSocket>,
        authorize: impl Fn() -> io::Result<()> + Sync,
    ) -> io::Result<Value> {
        authorize()?;
        let mut body = self.proof(mailbox, action, payload).await?;
        body.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        authorize()?;
        let result = match active {
            Some(socket) => socket.request(action, &body, None).await,
            None => self.account_socket.request(action, &body).await,
        };
        match result {
            Ok(Some(reply)) => return reply.into_value(action),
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
                count(Upstream::Retry);
                body = self.proof(mailbox, action, payload).await?;
                body.as_object_mut()
                    .unwrap()
                    .extend(fields.as_object().unwrap().clone());
            }
            Err(error) => {
                if error.kind() == io::ErrorKind::InvalidData {
                    *active = None;
                }
                return Err(error);
            }
        }
        authorize()?;
        self.http.post(action, &body).await
    }

    async fn bridge_presence(&self, mailbox: &str, packet: &str) -> io::Result<Value> {
        let payload = hex::encode(Sha256::digest(packet.as_bytes()));
        let mut body = self.proof(mailbox, "presence-bridge", &payload).await?;
        body["packet"] = json!(packet);
        match self
            .account_socket
            .negotiated("presence-bridge", &body)
            .await?
        {
            Some(reply) => Ok(reply),
            None => self.http.post("presence-bridge", &body).await,
        }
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
        MailPage::decode(
            self.remote
                .signed_request(
                    &self.mailbox,
                    "read",
                    &format!("page-v2:{cursor}"),
                    json!({"after":cursor, "lifetime":1}),
                    socket,
                    || self.check_mail_authority(),
                )
                .await?,
        )
    }

    fn import(&self, cursor: i64, page: MailPage, stop: watch::Receiver<bool>) -> io::Result<i64> {
        page.visit(&self.mailbox_id, cursor, |event, previous, item| {
            if *stop.borrow() {
                return Ok(false);
            }
            let proof = json!({"id":item.id,"cursor":item.cursor,"expires":item.expires,"signature":item.signature});
            let expires = self.remote.http.verify_receipt(&self.remote.account,&self.mailbox,event.id.as_bytes(),&proof)?;
            self.with_mail_authority(|| {
                self.store
                    .import_office_mail(&self.progress, event, previous, item.cursor, expires as u64)
                    .map_err(io::Error::other)
            })?;
            Ok(true)
        })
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
        expires_ms: u64,
        socket: &mut Option<MailSocket>,
    ) -> io::Result<bool> {
        let result = self
            .remote
            .signed_request(
                &self.mailbox,
                "deposit",
                &format!(
                    "until-v1:{expires_ms}:{}",
                    hex::encode(Sha256::digest(wire))
                ),
                json!({"event":hex::encode(wire),"expires":expires_ms}),
                socket,
                || self.check_mail_authority(),
            )
            .await;
        // A terminal refusal on this authorized route releases the export
        // cursor only. It is never a custody receipt or a delivery signal.
        let receipt = match result {
            Err(e) if e.get_ref().is_some_and(|e| e.is::<DepositGone>()) => return Ok(false),
            result => result?,
        };
        let end =
            self.remote
                .http
                .verify_receipt(&self.remote.account, &self.mailbox, id, &receipt)?;
        if end as u64 > expires_ms {
            return Err(invalid("upstream extended custody"));
        }
        Ok(true)
    }

    async fn export_arrival(
        self: &Arc<Self>,
        arrival: mesh_talk_core::postoffice::live::Arrival,
        stop: &mut watch::Receiver<bool>,
    ) -> io::Result<()> {
        if !self.publish || arrival.mailbox.as_bytes() != &self.mailbox_id {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.check_mail_authority()?;
        let store = self.store.clone();
        let checkpoint = self.progress.clone();
        let item = tokio::task::spawn_blocking(move || {
            let cursor = checkpoint.export_cursor()?;
            if checkpoint.export_excluded(arrival.id.as_bytes())? {
                return Ok(None);
            }
            Ok::<_, mesh_talk_core::eventlog::LogError>(
                store
                    .live_mail(&arrival)?
                    .filter(|item| item.cursor > cursor),
            )
        })
        .await
        .map_err(io::Error::other)?
        .map_err(io::Error::other)?;
        let Some(item) = item else { return Ok(()) };
        let mut socket = None;
        let started = Instant::now();
        let accepted = tokio::select! {
            biased;
            _ = stopped(stop) => return Ok(()),
            result = self.deposit(&item.id, &item.wire, item.expires_ms, &mut socket) => result?,
        };
        if !accepted {
            return Ok(());
        }
        note(Stage::Exported, started.elapsed());
        let upstream = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            upstream.with_mail_authority(|| {
                upstream
                    .progress
                    .exported_ahead(&item.id, item.cursor)
                    .map_err(io::Error::other)
            })
        })
        .await
        .map_err(io::Error::other)?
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
        let mut items = page.items.into_iter();
        while let Some(item) = items.next() {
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
                let started = Instant::now();
                let accepted = tokio::select! {
                    biased;
                    _ = stopped(stop) => return Ok(false),
                    result = self.deposit(&item.id, &item.wire, item.expires_ms, socket) => result?,
                };
                if accepted {
                    note(Stage::Repaired, started.elapsed());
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
            // A shared writer must return to pending live mail after one
            // paced upload. Never yield before committing the export cursor.
            if !excluded && self.remote.admission.is_some() && items.len() > 0 {
                return Ok(true);
            }
        }
        Ok(page.more)
    }

    async fn session(self: &Arc<Self>, stop: &mut watch::Receiver<bool>) -> io::Result<()> {
        self.check_mail_authority()?;
        let mut changes = self.store.subscribe_changes();
        let subscription = tokio::select! {
            biased;
            _ = stopped(stop) => return Ok(()),
            result = self.remote.subscribe(&self.mailbox, self.gate.is_some(), None) => result,
        };
        let mut socket = match subscription {
            Ok((socket, _)) => Some(MailSocket::new(socket)),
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
                        Err(_) => {count(Upstream::Retry); export_retry = Instant::now() + Duration::from_secs(5);},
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
                Err(_) => count(Upstream::Retry),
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

    #[tokio::test]
    async fn account_upstream_starts_and_retires_during_stalled_proxy_handshake() {
        let root = tempfile::tempdir().unwrap();
        let relay = DeviceIdentity::generate();
        let (ed, x) = relay.secret_bytes();
        let store = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "loopback-test",
            relay,
        )
        .unwrap();
        let grants = root.path().join("grants.json");
        fs::write(
            &grants,
            json!([{"role":"account","account":hex::encode([12;32])}]).to_string(),
        )
        .unwrap();
        let (_, office) = super::super::office_http::router(
            store.clone(),
            DeviceIdentity::from_secret_bytes(ed, x),
            &grants,
            None,
            "https://example.org".parse().unwrap(),
            None,
            None,
        )
        .unwrap();
        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = root.path().join("network.json");
        fs::write(
            &config,
            json!({
                "url":"https://office.invalid", "key":hex::encode([11;32]),
                "network":format!("4d544e31{}", "00".repeat(28)), "discover":true, "publish":true,
                "loopback_proxy_port":proxy.local_addr().unwrap().port(),
            })
            .to_string(),
        )
        .unwrap();
        let connector = OfficeConnector::open_all(&[config], ed, x, &store, Some(office))
            .unwrap()
            .pop()
            .unwrap();
        let (stop, receiver) = watch::channel(false);
        let run = connector.run(receiver);
        tokio::pin!(run);
        let _held = tokio::select! {
            result = proxy.accept() => result.unwrap(),
            _ = &mut run => panic!("upstream returned before attempting discovery"),
            _ = tokio::time::sleep(Duration::from_secs(10)) => panic!("missing discovery connection"),
        };
        stop.send(true).unwrap();
        timeout(Duration::from_secs(5), run)
            .await
            .expect("shutdown must cancel the pending handshake");
    }

    #[test]
    fn rejects_conflicting_upstream_authorities_before_startup() {
        let root = tempfile::tempdir().unwrap();
        let relay = DeviceIdentity::generate();
        let (ed, x) = relay.secret_bytes();
        let store = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "loopback-test",
            relay,
        )
        .unwrap();
        let paths = [root.path().join("a.json"), root.path().join("b.json")];
        let check = |paths: &[PathBuf]| {
            OfficeConnector::open_all(paths, ed, x, &store, None)
                .err()
                .expect("invalid configuration")
                .to_string()
        };
        assert_eq!(
            check(&vec![paths[0].clone(); MAX_UPSTREAMS + 1]),
            "at most six office upstreams"
        );
        let first = json!({
            "url": "https://a.example", "key": hex::encode([11; 32]),
            "account": hex::encode([12; 32]), "discover": true,
        });
        fs::write(&paths[0], first.to_string()).unwrap();
        let mut other = first.clone();
        fs::write(&paths[1], other.to_string()).unwrap();
        assert_eq!(check(&paths), "duplicate upstream origin or key");
        other["account"] = json!(hex::encode([14; 32]));
        other["url"] = json!("https://A.example:443/");
        fs::write(&paths[1], other.to_string()).unwrap();
        assert_eq!(check(&paths), "account discovery requires a LAN office");
        for (field, value) in [
            ("key", json!(hex::encode([13; 32]))),
            ("url", json!("https://b.example")),
            ("loopback_proxy_port", json!(9090)),
            ("ca_der", json!("other.der")),
            ("discover", json!(false)),
        ] {
            let mut conflicting = other.clone();
            conflicting[field] = value;
            fs::write(&paths[1], conflicting.to_string()).unwrap();
            assert_eq!(check(&paths), "duplicate upstream origin or key");
        }
        other = first.clone();
        other["url"] = json!("https://b.example");
        fs::write(&paths[1], other.to_string()).unwrap();
        assert_eq!(check(&paths), "duplicate upstream origin or key");
        other["key"] = json!(hex::encode([13; 32]));
        fs::write(&paths[1], other.to_string()).unwrap();
        assert_eq!(check(&paths), "account discovery requires a LAN office");
        let mut fixed = other.clone();
        fixed["discover"] = json!(false);
        fixed["mailbox"] = json!(hex::encode([15; 32]));
        fs::write(&paths[1], fixed.to_string()).unwrap();
        assert_eq!(
            check(&paths),
            "cannot mix discovery, transit and fixed routes for one account"
        );
        other["url"] = json!("https://A.example:443/");
        fs::write(&paths[1], other.to_string()).unwrap();
        assert_eq!(check(&paths), "duplicate upstream origin or key");
    }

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
        let office = DeviceIdentity::generate();
        let key = office.public().ed25519_pub;
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            * 1000
            + 86_400_123;
        fs::write(
            &settings,
            json!({
                "url": "https://office.example/",
                "key": hex::encode(key),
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
            let OfficeConnector::Mailbox(upstream) =
                OfficeConnector::open_all(std::slice::from_ref(&settings), ed, x, &store, None)
                    .unwrap()
                    .pop()
                    .unwrap()
            else {
                panic!("expected a fixed upstream mailbox")
            };
            upstream
        };
        let make_item = |cursor: i64, event: &Event| {
            let id = event.id.to_hex();
            let proof = mesh_talk_protocol::mailbox::browser::custody_text(
                &hex::encode([12; 32]),
                &hex::encode(event.conversation_id.as_bytes()),
                &id,
                &cursor.to_string(),
                &expires.to_string(),
            );
            MailItem {
                cursor,
                id,
                expires: Some(expires as i64),
                signature: Some(hex::encode(office.sign(proof.as_bytes()))),
                event: hex::encode(bincode::serialize(event).unwrap()),
            }
        };
        let (_stop, rx) = watch::channel(false);
        let upstream = open();
        assert_eq!(upstream.progress.cursor().unwrap(), 0);
        for expiry in [None, Some(expires as i64 + 1)] {
            let mut forged = make_item(1, &first);
            forged.expires = expiry;
            assert!(
                upstream
                    .import(
                        0,
                        MailPage {
                            items: vec![forged],
                            more: false
                        },
                        rx.clone()
                    )
                    .is_err()
            );
            assert_eq!(upstream.progress.cursor().unwrap(), 0);
        }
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
            .office_ingress(key, [12; 32], account::CONTROL)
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
        assert!(gated.export_excluded(second.id.as_bytes()).unwrap());
        assert_eq!(gated.cursor().unwrap(), 0);
        let retained = upstream
            .store
            .browser_mail_page(&first.conversation_id, 0)
            .unwrap();
        assert_eq!(retained.items.len(), 2);
        assert_eq!(retained.items[1].id, *second.id.as_bytes());
        assert!(
            retained
                .items
                .iter()
                .all(|item| item.expires_ms == expires / 1000 * 1000)
        );
        let earlier = expires - 60_000;
        upstream.store.ingest_bridge(&second, earlier).unwrap();
        upstream.store.ingest_bridge(&second, expires).unwrap();
        assert!(upstream.store.ingest_bridge(&second, 1).is_err());
        let page = upstream
            .store
            .browser_mail_page(&first.conversation_id, 0)
            .unwrap();
        assert_eq!(page.items.len(), 2);
        assert!(
            page.items
                .iter()
                .all(|item| item.expires_ms == earlier / 1000 * 1000)
        );
    }
}
