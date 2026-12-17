//! A browser proves possession of its enrolled signing key for each lookup.
//! Outstanding challenges belong to the lifetime of this gateway listener.
mod account;
use super::Node;
use crate::discovery::Announce;
use crate::identity::device::{DeviceIdentity, PublicIdentity};
use rand_core::{OsRng, RngCore};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Grants {
    file: crate::storage::record_log::EncryptedRecordLog<PublicIdentity>,
    devices: Vec<PublicIdentity>,
}
pub struct BrowserAccess {
    offices: Vec<account::OfficeHint>,
    grants: tokio::sync::RwLock<Grants>,
    node: Arc<Node>,
    last_warning: Mutex<Option<Instant>>,
    challenges: Mutex<HashMap<[u8; 32], Instant>>,
    // One short window per granted phone, no plaintext or persistent offsets.
    history_windows: Mutex<HashMap<String, account::HistoryWindow>>,
}

impl BrowserAccess {
    pub fn open(
        node: Arc<Node>,
        directory: &std::path::Path,
        password: &str,
    ) -> Result<Self, super::NodeError> {
        let path = directory.join(format!("browser-access-{}.log", node.account_id()));
        let (file, devices) =
            crate::storage::record_log::EncryptedRecordLog::open(&path, password, b"MTBWG1")?;
        if devices.len() > 64 {
            return Err(super::NodeError::InvalidInput(
                "browser grant limit exceeded".into(),
            ));
        }
        // A host advertises only public endpoints. No office credentials
        // or automatic consent are shared between accounts on this machine.
        let offices = std::env::var("MESH_TALK_PWA_OFFICES")
            .ok()
            .and_then(|value| account::office_hints(&value))
            .unwrap_or_default();
        Ok(Self {
            offices,
            node,
            grants: tokio::sync::RwLock::new(Grants { file, devices }),
            last_warning: Mutex::default(),
            challenges: Mutex::default(),
            history_windows: Mutex::default(),
        })
    }
    pub async fn enroll(
        &self,
        device: PublicIdentity,
        signature: [u8; 64],
    ) -> Result<crate::identity::account::DeviceCertificate, super::NodeError> {
        let mut grants = self.grants.write().await;
        let exists = grants.devices.contains(&device);
        if !exists && grants.devices.len() >= 64 {
            return Err(super::NodeError::Authorization(
                "browser grant limit reached".into(),
            ));
        }
        let certificate = self
            .node
            .approve_browser_device(device.clone(), signature)
            .await?;
        if !exists {
            grants.file.append(&device)?;
            grants.devices.push(device);
        }
        Ok(certificate)
    }
    pub async fn revoke(&self, fingerprint: &str) -> Result<bool, super::NodeError> {
        let mut grants = self.grants.write().await;
        let remaining: Vec<_> = grants
            .devices
            .iter()
            .filter(|d| d.user_id() != fingerprint)
            .cloned()
            .collect();
        if remaining.len() == grants.devices.len() {
            return Ok(false);
        }
        grants.file.rewrite(&remaining)?;
        grants.devices = remaining;
        self.history_windows
            .lock()
            .expect("phone history windows")
            .remove(fingerprint);
        Ok(true)
    }
    pub(crate) async fn subscribe_phone(
        &self,
        device: &PublicIdentity,
        nonce: [u8; 32],
        signature: [u8; 64],
    ) -> Result<
        (
            tokio::sync::watch::Receiver<super::DesktopUiRevisions>,
            tokio::sync::watch::Receiver<u64>,
        ),
        super::NodeError,
    > {
        self.authenticate(
            device,
            nonce,
            b"mesh-talk-browser-events-v1",
            &[],
            signature,
        )?;
        self.phone_authorized(device).await?;
        Ok((
            self.node.subscribe_desktop_ui_changes(),
            self.node.subscribe_roster_changes(),
        ))
    }

    pub(crate) async fn phone_authorized(
        &self,
        device: &PublicIdentity,
    ) -> Result<(), super::NodeError> {
        let _grant = self.granted(device).await?;
        self.require_certified(device)
    }
    async fn granted(
        &self,
        device: &PublicIdentity,
    ) -> Result<tokio::sync::RwLockReadGuard<'_, Grants>, super::NodeError> {
        let grants = self.grants.read().await;
        if !grants.devices.contains(device) {
            return Err(super::NodeError::Authorization(
                "browser access revoked".into(),
            ));
        }
        Ok(grants)
    }

    /// Echo a fresh client nonce in a gateway-signed challenge so a changed
    /// address cannot solicit the phone's identity or intended recipient.
    pub fn challenge(&self, client: &[u8; 32]) -> Option<([u8; 32], [u8; 64])> {
        let now = Instant::now();
        let mut nonce = [0; 32];
        OsRng.fill_bytes(&mut nonce);
        {
            let mut pending = self.challenges.lock().expect("browser challenges");
            pending.retain(|_, expires| *expires > now);
            if pending.len() >= 256 {
                return None;
            }
            pending.insert(nonce, now + Duration::from_secs(30));
        }
        let signed = [b"mesh-talk-browser-challenge-v1".as_slice(), client, &nonce].concat();
        Some((nonce, self.node.identity.sign(&signed)))
    }

    fn authenticate(
        &self,
        device: &PublicIdentity,
        nonce: [u8; 32],
        domain: &[u8],
        payload: &[u8],
        signature: [u8; 64],
    ) -> Result<(), super::NodeError> {
        let denied = || super::NodeError::Authorization("browser lookup denied".into());
        let expires = self
            .challenges
            .lock()
            .expect("browser challenges")
            .remove(&nonce)
            .ok_or_else(denied)?;
        if expires <= Instant::now() {
            return Err(denied());
        }
        let source = self.node.identity.public();
        let signed = [domain, &source.ed25519_pub, &nonce, payload].concat();
        if !DeviceIdentity::verify(&device.ed25519_pub, &signed, &signature) {
            return Err(denied());
        }
        Ok(())
    }

    /// The signed target is a device fingerprint. Expose only an exact, policy-
    /// eligible native proof. A lookup grants no network route or message access.
    pub async fn recipient(
        &self,
        device: &PublicIdentity,
        nonce: [u8; 32],
        target: [u8; 16],
        signature: [u8; 64],
    ) -> Result<Option<Announce>, super::NodeError> {
        self.authenticate(
            device,
            nonce,
            b"mesh-talk-browser-recipient-v1",
            &target,
            signature,
        )?;
        let _grant = self.granted(device).await?;
        let _transition = self.node.privacy.gate.read().await;
        self.require_certified(device)?;
        Ok(self.recipient_proof(&hex::encode(target)))
    }

    fn require_certified(&self, device: &PublicIdentity) -> Result<(), super::NodeError> {
        if !self
            .node
            .account_devices
            .lock()
            .expect("account devices")
            .is_certified_device(device, &self.node.account_id())
        {
            return Err(super::NodeError::Authorization(
                "browser lookup denied".into(),
            ));
        }
        Ok(())
    }

    fn recipient_proof(&self, id: &str) -> Option<Announce> {
        self.node.historical_identity_proof(id).filter(|p| {
            !p.post_office
                && p.account_cert.is_some()
                && p.verify()
                && self.node.known_account_allowed(&p.public())
                && self.node.personal_peer_allowed(&p.public(), Some(p))
        })
    }

    /// Current DM peers first, then offline accounts with history. Never export routes or
    /// addresses. Release its mutex before looking up privacy proofs.
    pub async fn contacts(
        &self,
        device: &PublicIdentity,
        nonce: [u8; 32],
        signature: [u8; 64],
        avatars: &std::collections::HashMap<String, String>,
    ) -> Result<Vec<serde_json::Value>, super::NodeError> {
        self.authenticate(
            device,
            nonce,
            b"mesh-talk-browser-contacts-v1",
            &[],
            signature,
        )?;
        let _grant = self.granted(device).await?;
        let _transition = self.node.privacy.gate.read().await;
        self.require_certified(device)?;
        let own = self.node.account_id();
        let now = Instant::now();
        let mut online = std::collections::HashSet::new();
        let mut peers: Vec<_> = self
            .node
            .roster
            .lock()
            .expect("roster")
            .peer_records()
            .filter(|p| !p.post_office && p.account_id.as_ref().is_some_and(|id| id != &own))
            .map(|p| {
                if p.presence_deadline(now).is_some() {
                    online.insert(p.account_id.clone());
                }
                (p.last_seen, p.public.clone(), p.account_id.clone())
            })
            .collect();
        peers.sort_unstable_by_key(|p| std::cmp::Reverse(p.0));
        let cached = self.node.cached_routing_peers();
        let candidates: Vec<_> = cached
            .iter()
            .filter_map(|p| p.account_id.clone())
            .filter(|id| id != &own)
            .collect();
        if !candidates.is_empty() {
            let previous = self.node.contact_history_account_ids(&candidates)?;
            peers.extend(
                cached
                    .into_iter()
                    .filter(|p| {
                        !p.post_office
                            && p.account_id
                                .as_ref()
                                .is_some_and(|id| id != &own && previous.contains(id))
                    })
                    .map(|p| (p.last_seen, p.public, p.account_id)),
            );
        }
        let mut accounts = std::collections::HashSet::new();
        let mut remaining = 256 * 1024;
        Ok(peers
            .into_iter()
            .filter_map(|(_, public, account)| {
                let proof = self.recipient_proof(&public.user_id())?;
                (proof.tcp_port != 0
                    && proof.public() == public
                    && proof.account_id() == account
                    && accounts.insert(account))
                .then_some(proof)
            })
            .take(64)
            .map(|proof| {
                let mut row = serde_json::json!(proof);
                row["online"] = online.contains(&proof.account_id()).into();
                if remaining >= 48 * 1024
                    && let Some(account) = proof.account_id()
                    && let Ok(Some((revision, avatar))) = self
                        .node
                        .account_profiles
                        .phone_avatar(&account, avatars.get(&account).map(String::as_str))
                    && avatar.as_ref().is_none_or(|v| v.len() <= 48 * 1024)
                {
                    remaining -= avatar.as_ref().map_or(0, Vec::len);
                    row["avatarRevision"] = revision.into();
                    row["avatar"] = avatar.and_then(|v| String::from_utf8(v).ok()).into();
                }
                // Bind the native profile projection and liveness to this
                // authenticated lookup without changing the peer announcement.
                let projection = serde_json::json!([
                    "mesh-talk-phone-profile-v1",
                    hex::encode(nonce),
                    proof.user_id,
                    row["online"],
                    row["avatarRevision"],
                    row["avatar"]
                ]);
                row["profileProof"] =
                    hex::encode(self.node.identity.sign(projection.to_string().as_bytes())).into();
                row
            })
            .collect())
    }

    pub async fn submit(
        &self,
        author: Announce,
        nonce: [u8; 32],
        target: [u8; 16],
        event_bytes: &[u8],
        signature: [u8; 64],
    ) -> Result<Vec<u8>, super::NodeError> {
        use super::NodeError;
        let denied = || NodeError::Authorization("message submission denied".into());
        let event = decode_event(event_bytes).ok_or_else(denied)?;
        let public = author.public();
        self.authenticate(
            &public,
            nonce,
            b"mesh-talk-browser-submit-v1",
            &[target.as_slice(), event.id.as_bytes()].concat(),
            signature,
        )?;
        let _grant = self.granted(&author.public()).await?;
        let peer = self.route(&author, target).await?;
        if !valid_message(&author, &peer.public, &event) {
            return Err(denied());
        }
        self.exchange(peer, SUBMIT, &(author, event)).await
    }

    pub async fn pull(
        &self,
        author: Announce,
        nonce: [u8; 32],
        target: [u8; 16],
        sequence: u64,
        signature: [u8; 64],
    ) -> Result<Vec<u8>, super::NodeError> {
        self.authenticate(
            &author.public(),
            nonce,
            b"mesh-talk-browser-pull-v1",
            &[target.as_slice(), &sequence.to_le_bytes()].concat(),
            signature,
        )?;
        let _grant = self.granted(&author.public()).await?;
        let peer = self.route(&author, target).await?;
        self.exchange(peer, PULL, &(author, sequence)).await
    }

    async fn route(
        &self,
        author: &Announce,
        target: [u8; 16],
    ) -> Result<crate::discovery::PeerRecord, super::NodeError> {
        use super::NodeError;
        let denied = || NodeError::Authorization("browser route denied".into());
        let public = author.public();
        {
            let _guard = self.node.privacy.gate.read().await;
            let target_id = hex::encode(target);
            let proof = self
                .node
                .historical_identity_proof(&target_id)
                .ok_or_else(denied)?;
            if !author.verify()
                || author.account_id().as_deref() != Some(&self.node.account_id())
                || !self
                    .node
                    .account_devices
                    .lock()
                    .expect("account devices")
                    .is_certified_device(&public, &self.node.account_id())
                || proof.post_office
                || !proof.verify()
                || proof.account_cert.is_none()
                || !self.node.known_account_allowed(&proof.public())
                || !self
                    .node
                    .personal_peer_allowed(&proof.public(), Some(&proof))
            {
                return Err(denied());
            }
            self.node
                .roster
                .lock()
                .expect("roster")
                .get(&target_id)
                .filter(|p| {
                    p.public == proof.public()
                        && !p.post_office
                        && p.account_id == proof.account_id()
                })
                .cloned()
                .ok_or(NodeError::UnknownPeer(target_id))
        }
    }

    pub(crate) fn submission_busy(error: &super::NodeError) -> bool {
        matches!(error, super::NodeError::Session(super::session::SessionError::Transport(e))
            if super::session_pool::local_capacity_busy(e))
    }

    pub(crate) fn warn_submission(&self, reason: &'static str, status: u16) {
        let mut last = self.last_warning.lock().expect("phone warning");
        if last.is_none_or(|at| at.elapsed() >= Duration::from_secs(10)) {
            *last = Some(Instant::now());
            drop(last);
            log::warn!(target: "mesh_talk::delivery", "phone submission failed reason={reason} status={status}");
        }
    }

    async fn exchange(
        &self,
        peer: crate::discovery::PeerRecord,
        method: &[u8],
        request: &impl serde::Serialize,
    ) -> Result<Vec<u8>, super::NodeError> {
        use super::session_pool::AuthenticationAdmission;
        use super::{NodeError, session::SessionError};
        let admission = if method == SUBMIT {
            AuthenticationAdmission::PhoneSubmit
        } else {
            AuthenticationAdmission::Backpressure
        };
        let mut channel = self
            .node
            .privacy_dial_with_admission(peer.addr, &peer.public, admission)
            .await
            .map_err(|e| NodeError::Session(SessionError::Transport(e)))?;
        // Discovery and account authority may change while the handshake is pending.
        let account = self.node.authenticated_peer_account(&channel);
        if account.is_none() || account != peer.account_id {
            return Err(NodeError::Authorization("browser route denied".into()));
        }
        let body = bincode::serialize(request)
            .map_err(|_| NodeError::InvalidInput("invalid request".into()))?;
        channel
            .send(&[method, &body].concat())
            .await
            .map_err(|e| NodeError::Session(SessionError::Transport(e)))?;
        channel
            .recv()
            .await
            .map_err(|e| NodeError::Session(SessionError::Transport(e)))
    }
}

use crate::eventlog::{Event, EventKind};
use bincode::Options;
pub(super) const PULL: &[u8] = b"MTBP1";
pub(super) const SUBMIT: &[u8] = b"MTBD1";

fn decode_event(bytes: &[u8]) -> Option<Event> {
    if bytes.len() > 12 * 1024 {
        return None;
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(12 * 1024)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .ok()
}
fn valid_message(author: &Announce, recipient: &PublicIdentity, event: &Event) -> bool {
    author.name.len() <= 1024
        && author.tcp_port == 0
        && !author.post_office
        && event.kind == EventKind::Message
        && event.parents.len() <= 1
        && event.ciphertext.len() <= 10 * 1024
        && event.author.ed25519_pub() == &author.ed25519_pub
        && (event.conversation_id
            == super::conversation::dm_conversation_id(&author.public(), recipient)
            || event.conversation_id
                == super::delivery_receipt::delivery_conversation_id(&author.public(), recipient))
        && event.is_canonical()
        && event.verify_integrity()
        && event.verify_signature()
}

impl Node {
    pub(super) fn browser_reply(&self, gateway: &Announce, body: &[u8]) -> Option<Vec<u8>> {
        if body.len() > 2048 {
            return None;
        }
        let (author, seq): (Announce, u64) = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(2048)
            .reject_trailing_bytes()
            .deserialize(body)
            .ok()?;
        let phone = author.public();
        if !gateway.verify()
            || gateway.post_office
            || !author.verify()
            || author.account_cert.is_none()
            || author.account_id() != gateway.account_id()
            || !self.personal_peer_allowed(&gateway.public(), Some(gateway))
            || !self
                .historical_author(&phone.ed25519_pub)
                .is_some_and(|prior| {
                    // Both records are authenticated. WebCrypto may randomize the signature
                    // over otherwise identical announcement bytes.
                    prior.public() == phone
                        && prior.account_cert == author.account_cert
                        && prior.user_id == author.user_id
                        && prior.name == author.name
                        && prior.tcp_port == author.tcp_port
                        && prior.post_office == author.post_office
                })
            || author.tcp_port != 0
            || !self.account_allowed(&phone, Some(&author))
            || !self.personal_peer_allowed(&phone, Some(&author))
            || seq == 0
        {
            return None;
        }
        let own = self.identity.public();
        let conv = super::conversation::dm_conversation_id(&own, &phone);
        let id = self
            .log
            .lock()
            .ok()?
            .repository()
            .ok()?
            .authored_header(
                &conv,
                crate::eventlog::Author::from_ed25519(own.ed25519_pub),
                seq,
            )
            .ok()?
            .map(|h| h.id);
        let Some(id) = id else {
            return Some(Vec::new());
        };
        let store = self.sync_store(&phone);
        let ev = store
            .lock()
            .ok()?
            .authorized_event_page(&conv, &[id].into_iter().collect(), 12 * 1024)
            .ok()?
            .pop()?;
        if ev.kind != EventKind::Message || ev.ciphertext.len() > 10 * 1024 {
            return None;
        }
        bincode::serialize(&ev).ok()
    }

    pub(super) fn receive_browser_message(
        &self,
        gateway: &Announce,
        body: &[u8],
    ) -> Option<Vec<u8>> {
        if body.len() > 16 * 1024 {
            return None;
        }
        let (author, event): (Announce, Event) = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(16 * 1024)
            .reject_trailing_bytes()
            .deserialize(body)
            .ok()?;
        let public = author.public();
        if !gateway.verify()
            || gateway.post_office
            || gateway.account_cert.is_none()
            || !author.verify()
            || author.account_id() != gateway.account_id()
            || author.account_id().as_deref() == Some(&self.account_id())
            || !self.account_allowed(&public, Some(&author))
            || !self.personal_peer_allowed(&public, Some(&author))
            || !self.personal_peer_allowed(&gateway.public(), Some(gateway))
            || self
                .historical_author(&author.ed25519_pub)
                .is_some_and(|prior| {
                    prior.public() != public || prior.account_id() != author.account_id()
                })
            || !valid_message(&author, &self.identity.public(), &event)
        {
            return None;
        }
        let mut delivery = self.delivery.lock().expect("delivery");
        self.recover_delivery(&mut delivery).ok()?;
        let id = event.id;
        if event.conversation_id
            == super::delivery_receipt::delivery_conversation_id(&self.identity.public(), &public)
        {
            let opened = super::delivery_receipt::open_receipt(
                &self.identity,
                &self.account_id(),
                &author,
                &event,
            )?;
            self.process_delivery_control(
                super::delivery_receipt::ReceiptSource::Incoming(&event),
                &author,
                &mut delivery,
            );
            if delivery.status(opened.logical_id())
                != Some(super::delivery_store::DeliveryStatus::Delivered)
                || self
                    .log
                    .lock()
                    .ok()?
                    .get_verified_retained(&id)
                    .ok()?
                    .is_none()
            {
                return None;
            }
            return Some(
                self.identity
                    .sign(
                        &[
                            b"mesh-talk-browser-control-accepted-v1".as_slice(),
                            id.as_bytes(),
                        ]
                        .concat(),
                    )
                    .to_vec(),
            );
        }
        if !self.received.lock().expect("received").processed(id).ok()? {
            delivery
                .check_capacity(1, event.ciphertext.len() as u64)
                .ok()?;
            let (plain, _) = self
                .dm_ratchet
                .lock()
                .expect("ratchet")
                .prepare_decrypt(&self.identity, &public, &event.ciphertext)
                .ok()?;
            let envelope = super::DmEnvelope::decode(&plain)?;
            if Some(envelope.route.sender_account) != author.account_id()
                || envelope.route.recipient_account != self.account_id()
            {
                return None;
            }
        }
        {
            let mut privacy = self.privacy.state.write().ok()?;
            privacy.as_mut()?.proofs.record_browser(&author).ok()?;
        }
        let retained = {
            let mut log = self.log.lock().expect("event log");
            log.append(event).ok()?;
            log.get_verified_retained(&id).ok()??
        };
        self.accept_dm_event(&retained, &author, &mut delivery)
            .ok()??;
        Some(
            self.identity
                .sign(&[b"mesh-talk-browser-delivered-v1".as_slice(), id.as_bytes()].concat())
                .to_vec(),
        )
    }
}
