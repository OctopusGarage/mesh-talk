//! Multi-device pairing: linking codes, the pairing exchange, and account backfill. Split out of node.rs (one `impl Node` block per domain).

use super::node::now_millis;
use super::*;
use crate::eventlog::event::{ConversationId, EventId};
use crate::identity::account::Account;
use crate::identity::device::PublicIdentity;
use crate::node::pairing::PendingLink;
use crate::transport::{SecureChannel, TransportError};
use tokio::net::TcpStream;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PairingAccess {
    Legacy,
    Enroll,
    Install,
    Login,
}

/// A pairing code is valid for this long after it's shown (defense-in-depth TTL).
const PAIRING_TTL_MS: u64 = 120_000;
/// Wrong proofs before a pending code is invalidated (anti-brute-force, belt-and-braces).
const MAX_PAIRING_ATTEMPTS: u32 = 5;
const MAX_PAIRING_BACKFILL_RECORDS: usize = 4_096;
const MAX_PAIRING_BACKFILL_BYTES: usize = 64 * 1024 * 1024;

/// Includes admission/permit waits and staggered route attempts. Individual
/// authentication attempts retain the transport owner's adaptive deadlines.
const PAIRING_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(25);

/// Pairing stages are distinct from ordinary delivery and mailbox custody.
#[derive(Debug)]
pub enum LinkingError {
    NoDirectRoute,
    Connection(TransportError),
    ResponseTimeout,
    /// Clean EOF before any response frame; only this permits legacy negotiation.
    Closed,
    UpgradeRequired,
    InvalidResponse,
    Protocol(TransportError),
}

impl std::fmt::Display for LinkingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoDirectRoute => write!(
                f,
                "device linking needs a direct connection over a shared LAN or reachable VPN; a post office cannot carry pairing"
            ),
            Self::Connection(error) => write!(
                f,
                "could not connect directly to the pairing device: {error}"
            ),
            Self::ResponseTimeout => write!(
                f,
                "pairing response timed out; keep the other device open and generate a fresh code before trying again"
            ),
            Self::Closed => write!(
                f,
                "the other device closed the pairing request; check its current code and upgrade it before trying again"
            ),
            Self::UpgradeRequired => write!(
                f,
                "the source device does not support the required account linking data; prepare account access on it, check the code and upgrade it before trying again"
            ),
            Self::InvalidResponse => {
                write!(f, "the other device returned an invalid pairing response")
            }
            Self::Protocol(error) => write!(f, "pairing exchange failed: {error}"),
        }
    }
}

impl std::error::Error for LinkingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connection(error) | Self::Protocol(error) => Some(error),
            _ => None,
        }
    }
}

impl Node {
    /// Enter "link a device" mode: generate a one-time code to display. The next valid
    /// pairing request from a device proving this code is served the account secret.
    pub fn start_linking(&self) -> String {
        self.start_linking_for(false, None)
    }

    /// Authorize certificate-only enrollment. Native account export requires its own code.
    pub fn start_browser_linking(&self) -> String {
        self.start_linking_for(true, None)
    }

    /// Upper bound for observing a newly issued pairing code locally.
    pub const INVITATION_LIFETIME: std::time::Duration =
        std::time::Duration::from_millis(PAIRING_TTL_MS);

    /// Issue a fresh desktop code and observe only its consumption. This does
    /// not attest delivery, history transfer or sign-in on the other device.
    pub fn issue_computer_invitation(&self) -> (String, tokio::sync::oneshot::Receiver<()>) {
        self.issue_invitation(false)
    }

    pub(crate) fn issue_invitation(
        &self,
        browser_only: bool,
    ) -> (String, tokio::sync::oneshot::Receiver<()>) {
        let (consumed, receipt) = tokio::sync::oneshot::channel();
        (
            self.start_linking_for(browser_only, Some(consumed)),
            receipt,
        )
    }

    fn start_linking_for(
        &self,
        browser_only: bool,
        consumed: Option<tokio::sync::oneshot::Sender<()>>,
    ) -> String {
        let mut guard = self.pending_link.lock().expect("pending_link mutex");
        // Ordinary callers reuse a pending code. A verified desktop issuance
        // atomically replaces both the old code and its observer.
        if consumed.is_none()
            && let Some(pl) = guard.as_ref()
            && pl.browser_only == browser_only
            && now_millis().saturating_sub(pl.created_at_ms) <= PAIRING_TTL_MS
        {
            return pl.code.as_hex();
        }
        let code = PairingCode::generate();
        let hex = code.as_hex();
        *guard = Some(PendingLink {
            browser_only,
            code,
            created_at_ms: now_millis(),
            attempts: 0,
            consumed,
        });
        hex
    }

    /// Leave linking mode (clear any pending code).
    pub fn stop_linking(&self) {
        self.withdraw_invitation();
    }

    /// True only if withdrawal won the same lock as authorization. Otherwise
    /// the issuing channel owns the terminal outcome, which may still be in flight.
    pub fn withdraw_invitation(&self) -> bool {
        self.pending_link
            .lock()
            .expect("pending_link mutex")
            .take()
            .is_some()
    }

    /// Joiner side: dial `addr` (the linker, pinned to `peer_public`), prove `code_hex`,
    /// and receive the account secret + a certificate for this device.
    pub async fn link_to_device(
        &self,
        addr: std::net::SocketAddr,
        peer_public: &PublicIdentity,
        code_hex: &str,
    ) -> Result<LinkedAccount, NodeError> {
        self.link_to_device_if(addr, peer_public, code_hex, |commit| commit())
            .await
    }

    pub async fn link_to_device_if(
        &self,
        addr: std::net::SocketAddr,
        peer_public: &PublicIdentity,
        code_hex: &str,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<LinkedAccount, NodeError> {
        self.link_to_device_version_if(
            addr,
            peer_public,
            code_hex,
            false,
            |_| Ok(()),
            &mut authorize,
        )
        .await
    }
    pub async fn link_to_device_with_account_access_checked_if(
        &self,
        addr: std::net::SocketAddr,
        peer_public: &PublicIdentity,
        code_hex: &str,
        preflight: impl FnMut(&super::AccountAccessSnapshot) -> Result<(), NodeError> + Send,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<LinkedAccount, NodeError> {
        self.link_to_device_version_if(addr, peer_public, code_hex, true, preflight, authorize)
            .await
    }
    async fn link_to_device_version_if(
        &self,
        addr: std::net::SocketAddr,
        peer_public: &PublicIdentity,
        code_hex: &str,
        access_required: bool,
        mut preflight: impl FnMut(&super::AccountAccessSnapshot) -> Result<(), NodeError> + Send,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<LinkedAccount, NodeError> {
        let code = PairingCode::from_hex(code_hex)
            .ok_or_else(|| NodeError::Channel("invalid pairing code".into()))?;
        self.initiate_device_if(peer_public, &mut authorize).await?;
        let (wanted, wanted_revision) = self.device_sync_policy_snapshot();
        let (mut channel, resp, created_at_ms, access, profile) = self
            .pairing_response(addr, peer_public, &code, wanted.history, access_required)
            .await
            .map_err(|error| {
                if access_required
                    && matches!(error, LinkingError::Closed | LinkingError::InvalidResponse)
                {
                    NodeError::Linking(LinkingError::UpgradeRequired)
                } else {
                    NodeError::Linking(error)
                }
            })?;
        // Verify the returned cert really binds THIS device to THAT account.
        if !resp.cert.verify()
            || resp.cert.device_ed25519_pub != self.identity.public().ed25519_pub
            || resp.cert.account_ed25519_pub != resp.account_ed25519_pub
        {
            return Err(NodeError::Channel("pairing cert invalid".into()));
        }
        if access_required {
            let expected_account = self
                .roster
                .lock()
                .expect("roster mutex")
                .get(&peer_public.user_id())
                .filter(|peer| peer.public == *peer_public)
                .and_then(|peer| peer.account_id.clone());
            if expected_account.is_some_and(|id| id != resp.cert.account_id()) {
                return Err(NodeError::Linking(LinkingError::InvalidResponse));
            }
            let snapshot = access
                .as_ref()
                .ok_or(NodeError::Linking(LinkingError::UpgradeRequired))?;
            if !snapshot.valid_for(&resp.account_ed25519_pub) {
                return Err(NodeError::Linking(LinkingError::InvalidResponse));
            }
            if self
                .account_access
                .lock()
                .expect("account access mutex")
                .current(&snapshot.account_id())
                .is_some_and(|current| {
                    current.revision() > snapshot.revision()
                        || (current.revision() == snapshot.revision() && current != *snapshot)
                })
            {
                return Err(NodeError::Linking(LinkingError::InvalidResponse));
            }
            // Check host collisions before any target account credential is installed.
            preflight(snapshot)?;
        }
        // Receive the linker's account-history backfill (records until an empty frame),
        // so this device starts populated. Best-effort: stop on any recv error.
        let backfill = receive_pairing_backfill(&mut channel, wanted.history, || {
            self.device_sync_policy_snapshot().1 == wanted_revision
        })
        .await?;
        let account =
            Account::from_secret_bytes_with_created_at(resp.account_secret, created_at_ms)
                .ok_or_else(|| NodeError::Channel("invalid account creation metadata".into()))?;
        // Defense-in-depth: the cert binds `account_ed25519_pub`; make sure the secret we were
        // handed actually derives that same key, so a buggy/malicious linker can't pair us onto
        // a cert for one account while seeding a secret for another.
        if account.public().ed25519_pub != resp.account_ed25519_pub {
            return Err(NodeError::Channel(
                "pairing account secret does not match the certified account key".into(),
            ));
        }
        if profile.as_ref().is_some_and(|profile| {
            !profile.verify()
                || profile.account_ed25519_pub != resp.account_ed25519_pub
                || profile.created_at_ms != created_at_ms
        }) {
            return Err(NodeError::Linking(LinkingError::InvalidResponse));
        }
        if let Some(profile) = profile {
            authorize(&mut || {
                self.profiles
                    .lock()
                    .expect("profiles mutex")
                    .record(profile.clone())
                    .map_err(NodeError::Log)?;
                Ok(())
            })?;
        }
        if let Some(snapshot) = access {
            let mut persisted = false;
            authorize(&mut || {
                self.account_access
                    .lock()
                    .expect("account access mutex")
                    .merge(snapshot.clone())
                    .map_err(NodeError::Log)?;
                persisted = true;
                Ok(())
            })?;
            if !persisted {
                return Err(NodeError::Authorization(
                    "account access installation was not authorized".into(),
                ));
            }
        }
        if wanted.history
            && self.device_sync_policy_snapshot().1 == wanted_revision
            && self.device_sync_policy().history
        {
            authorize(&mut || {
                let _commit = self
                    .account_sync_commit
                    .lock()
                    .expect("account sync commit mutex not poisoned");
                if self.device_sync_policy_snapshot().1 != wanted_revision {
                    return Err(NodeError::Authorization(
                        "account sync policy changed".into(),
                    ));
                }
                self.import_account_backfill_for_account(&account.account_id(), &backfill)
            })?;
        }
        Ok(LinkedAccount {
            secret: resp.account_secret,
            created_at_ms,
            account_id: account.account_id(),
        })
    }

    /// Metadata-bearing V3 and credential-bearing V4 never downgrade on failure.
    async fn pairing_response(
        &self,
        addr: std::net::SocketAddr,
        peer_public: &PublicIdentity,
        code: &PairingCode,
        history: bool,
        access_required: bool,
    ) -> Result<
        (
            SecureChannel<TcpStream>,
            PairingResponse,
            Option<u64>,
            Option<super::AccountAccessSnapshot>,
            Option<super::AccountProfile>,
        ),
        LinkingError,
    > {
        let announce = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .announcement(peer_public)
            .cloned();
        if self
            .privacy_route_candidates(addr, peer_public, announce.as_ref())
            .is_empty()
        {
            return Err(LinkingError::NoDirectRoute);
        }
        let mut channel = tokio::time::timeout(
            PAIRING_CONNECT_TIMEOUT,
            self.privacy_dial_pairing(addr, peer_public),
        )
        .await
        .map_err(|_| {
            LinkingError::Connection(TransportError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "direct connection timed out",
            )))
        })?
        .map_err(LinkingError::Connection)?;
        let budget = self
            .sessions
            .control_timeout(peer_public, channel.tcp_peer_addr().unwrap_or(addr));
        let response = pairing_exchange(
            &mut channel,
            &self.identity.public(),
            peer_public,
            code,
            history,
            if access_required {
                PairingAccess::Enroll
            } else {
                PairingAccess::Legacy
            },
            budget,
        )
        .await?;
        Ok((channel, response.0, response.1, response.2, response.3))
    }

    /// Called under the privacy transition write gate and the pending invitation lock.
    fn register_linked_device(
        &self,
        public: &PublicIdentity,
    ) -> Result<(crate::identity::account::DeviceCertificate, u64), NodeError> {
        let certificate = self.account.certify(&public.ed25519_pub);
        let device = super::AccountDevice {
            public: public.clone(),
            certificate: certificate.clone(),
        };
        self.account_devices
            .lock()
            .expect("account devices")
            .insert(device.clone())?;
        // Persist first so privacy initialization can recover the binding after restart.
        if let Some(state) = self.privacy.state.write().expect("privacy state").as_mut() {
            state
                .proofs
                .authorize_linked_device(device, &self.account_id())
                .map_err(|e| NodeError::Log(crate::eventlog::LogError::Io(e)))?;
        }
        self.roster
            .lock()
            .expect("roster")
            .authorize_linked_account(public, &certificate);
        let generation = self
            .privacy
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .wrapping_add(1);
        self.sessions.clear();
        Ok((certificate, generation))
    }

    /// Accept a browser proof against the user's currently displayed invitation.
    /// The returned public certificate conveys no account signing or login secret.
    pub async fn approve_browser_device(
        &self,
        joiner: PublicIdentity,
        signature: [u8; 64],
    ) -> Result<crate::identity::account::DeviceCertificate, NodeError> {
        let denied = || NodeError::Authorization("invalid or expired device invitation".into());
        let transition = self.privacy.gate.write().await;
        let mut pending = self.pending_link.lock().expect("pending link");
        let invite = pending
            .as_mut()
            .filter(|p| p.browser_only)
            .ok_or_else(denied)?;
        if now_millis().saturating_sub(invite.created_at_ms) > PAIRING_TTL_MS {
            *pending = None;
            return Err(denied());
        }
        let source = self.identity.public();
        let mut info = b"mesh-talk-browser-enroll-v1".to_vec();
        info.extend(self.account.public().ed25519_pub);
        info.extend(source.ed25519_pub);
        info.extend(source.x25519_pub);
        info.extend(joiner.ed25519_pub);
        info.extend(joiner.x25519_pub);
        let mut challenge = zeroize::Zeroizing::new([0; 32]);
        let valid = self
            .identity
            .foundation_identity()
            .derive_peer_key(
                &joiner.x25519_pub,
                Some(invite.code.bytes()),
                &info,
                &mut challenge[..],
            )
            .is_ok()
            && crate::identity::device::DeviceIdentity::verify(
                &joiner.ed25519_pub,
                &challenge[..],
                &signature,
            );
        if !valid {
            invite.attempts += 1;
            if invite.attempts >= MAX_PAIRING_ATTEMPTS {
                *pending = None;
            }
            return Err(denied());
        }
        let (cert, _) = self.register_linked_device(&joiner)?;
        let consumed = pending.take().and_then(|invite| invite.consumed);
        drop(pending);
        drop(transition);
        if let Some(consumed) = consumed {
            let _ = consumed.send(());
        }
        Ok(cert)
    }

    /// Recovery after a joiner disconnects before saving its adopted secret.
    /// This permits only an inbound, pairing-only handshake; a valid current
    /// one-time code is still required before any account data is released.
    pub(in crate::node) fn pairing_retry_allowed(
        &self,
        public: &PublicIdentity,
        announce: Option<&crate::discovery::Announce>,
    ) -> bool {
        let pending = self.pending_link.lock().expect("pending_link mutex");
        if pending.as_ref().is_none_or(|pl| {
            pl.browser_only || now_millis().saturating_sub(pl.created_at_ms) > PAIRING_TTL_MS
        }) {
            return false;
        }
        if announce.is_none() {
            return true;
        }
        let Some(announce) = announce.filter(|a| a.public() == *public && a.valid_presence())
        else {
            return false;
        };
        self.privacy
            .state
            .read()
            .expect("privacy lock not poisoned")
            .as_ref()
            .is_some_and(|state| state.proofs.retired_link_binding(announce))
    }

    /// Linker side: handle a pairing request on an inbound (authenticated) channel.
    /// Releases the account secret only if a code is pending AND the request both
    /// proves it and binds the authenticated channel peer. Clears the code on success.
    pub(in crate::node) async fn serve_pairing_negotiated(
        self: &std::sync::Arc<Self>,
        channel: &mut SecureChannel<TcpStream>,
        req: PairingRequest,
        selected: Option<bool>,
        metadata: bool,
    ) {
        self.serve_pairing_version(channel, req, selected, metadata, PairingAccess::Legacy)
            .await;
    }
    pub(in crate::node) async fn serve_pairing_access(
        self: &std::sync::Arc<Self>,
        channel: &mut SecureChannel<TcpStream>,
        req: PairingRequest,
        history: bool,
    ) {
        self.serve_pairing_version(channel, req, Some(history), true, PairingAccess::Enroll)
            .await;
    }
    pub(in crate::node) async fn serve_pairing_install(
        self: &std::sync::Arc<Self>,
        channel: &mut SecureChannel<TcpStream>,
        req: PairingRequest,
        history: bool,
    ) {
        self.serve_pairing_version(channel, req, Some(history), true, PairingAccess::Install)
            .await;
    }
    pub(in crate::node) async fn serve_pairing_login(
        self: &std::sync::Arc<Self>,
        channel: &mut SecureChannel<TcpStream>,
        req: PairingRequest,
    ) {
        self.serve_pairing_version(channel, req, None, false, PairingAccess::Login)
            .await;
    }

    async fn serve_pairing_version(
        self: &std::sync::Arc<Self>,
        channel: &mut SecureChannel<TcpStream>,
        req: PairingRequest,
        selected: Option<bool>,
        metadata: bool,
        purpose: PairingAccess,
    ) {
        let access = if purpose != PairingAccess::Legacy {
            match self.account_access_snapshot() {
                Some(access) => Some(access),
                None => return,
            }
        } else {
            None
        };
        // Bind the proof to the Noise-authenticated peer.
        if req.joiner != *channel.peer_identity() {
            return;
        }
        let my_ed = self.identity.public().ed25519_pub;
        let verifies = |code: &PairingCode| {
            if purpose == PairingAccess::Login {
                code.verify_login(&my_ed, &req)
            } else if purpose == PairingAccess::Install {
                code.verify_install(&my_ed, &req, selected.unwrap_or(false))
            } else if purpose == PairingAccess::Enroll {
                code.verify_access(
                    &my_ed,
                    &req.joiner.ed25519_pub,
                    selected.unwrap_or(false),
                    &req.tag,
                )
            } else {
                match selected {
                    Some(history) if metadata => {
                        code.verify_metadata(&my_ed, &req.joiner.ed25519_pub, history, &req.tag)
                    }
                    Some(history) => {
                        code.verify_selected(&my_ed, &req.joiner.ed25519_pub, history, &req.tag)
                    }
                    None => code.verify(&my_ed, &req.joiner.ed25519_pub, &req.tag),
                }
            }
        };
        // Decide under the lock: reject if there's no pending code, it has expired, or the
        // proof is wrong (counting the attempt and burning the code after too many).
        let approved_login = {
            let _operation = self.privacy.gate.read().await;
            if !channel.io_admitted()
                || (!self.account_allowed(channel.peer_identity(), channel.peer_announcement())
                    && !self.pairing_retry_allowed(
                        channel.peer_identity(),
                        channel.peer_announcement(),
                    ))
            {
                return;
            }
            let mut guard = self.pending_link.lock().expect("pending_link mutex");
            let Some(pl) = guard.as_mut().filter(|p| !p.browser_only) else {
                return;
            };
            if now_millis().saturating_sub(pl.created_at_ms) > PAIRING_TTL_MS {
                *guard = None; // expired — invalidate
                return;
            }
            if !verifies(&pl.code) {
                pl.attempts += 1;
                if pl.attempts >= MAX_PAIRING_ATTEMPTS {
                    *guard = None; // too many wrong guesses — burn the code
                }
                return;
            }
            // A return consumes this exact invitation without changing device
            // inventory, privacy generations or any existing transport session.
            if purpose == PairingAccess::Login {
                guard.take()
            } else {
                None
            }
        };
        if let Some(invitation) = approved_login {
            if let Some(consumed) = invitation.consumed {
                let _ = consumed.send(());
            }
            if let Some(access) = access {
                let response = zeroize::Zeroizing::new(super::wire::frame(b"MTPS5", &access));
                let _ = channel.send(&response).await;
            }
            return;
        }
        // Serialize durable enrollment with privacy changes. A second request
        // authenticated before the transition cannot enroll under a stale guard.
        let profile = if access.is_some() {
            match self.account_profile(&self.account_id()) {
                Ok(profile) => profile,
                Err(error) => {
                    eprintln!("[pairing] profile read failed: {error}");
                    return;
                }
            }
        } else {
            None
        };
        let transition = self.privacy.gate.write().await;
        if !channel.io_admitted() {
            return;
        }
        let (cert, consumed) = {
            let mut pending = self.pending_link.lock().expect("pending_link mutex");
            if pending.as_ref().is_none_or(|pl| {
                pl.browser_only
                    || now_millis().saturating_sub(pl.created_at_ms) > PAIRING_TTL_MS
                    || !verifies(&pl.code)
            }) {
                return;
            }
            let cert = if purpose == PairingAccess::Install {
                // The receiver can validate and stage its own signed identity,
                // but a collision or withdrawal must leave no roster entry.
                self.account.certify(&req.joiner.ed25519_pub)
            } else {
                let Ok((cert, generation)) = self.register_linked_device(&req.joiner) else {
                    return;
                };
                self.guard_channel(channel, generation);
                cert
            };
            (cert, pending.take().and_then(|invite| invite.consumed))
        };
        drop(transition);
        if let Some(consumed) = consumed {
            let _ = consumed.send(());
        }
        let (offered, policy_revision) = self.device_sync_policy_snapshot();
        let resp = PairingResponse {
            account_secret: self.account.secret_bytes(),
            account_ed25519_pub: self.account.public().ed25519_pub,
            cert,
        };
        let sent = if let Some(access) = access {
            super::pairing::PairingAccessResponse {
                account: resp,
                access,
                created_at_ms: self.account.created_at_ms(),
                profile,
            }
            .send(channel)
            .await
        } else {
            let response = zeroize::Zeroizing::new(if metadata {
                resp.encode_metadata(self.account.created_at_ms())
            } else {
                resp.encode()
            });
            channel.send(&response).await
        };
        if sent.is_err() {
            return;
        }
        // Backfill: stream our account history so the new device starts populated,
        // then an empty frame as terminator. Best-effort — failures just mean the
        // joiner backfills nothing.
        if selected.unwrap_or(true) && offered.history {
            let mut total_bytes = 0usize;
            let Ok(records) = self
                .account_blocking(|node| node.export_account_backfill())
                .await
            else {
                return;
            };
            for rec in records {
                if self.device_sync_policy_snapshot().1 != policy_revision {
                    return;
                }
                let encoded = rec.encode();
                if total_bytes.saturating_add(encoded.len()) > MAX_PAIRING_BACKFILL_BYTES {
                    break;
                }
                total_bytes += encoded.len();
                if channel.send(&encoded).await.is_err() {
                    return;
                }
            }
        }
        if self.device_sync_policy_snapshot().1 != policy_revision
            || channel.send(&[]).await.is_err()
        {
            return;
        }
        if purpose == PairingAccess::Install {
            // Only this same authenticated stream can acknowledge publication.
            // Hold no privacy or invitation lock while the target stages data.
            let Ok(Ok(receipt)) =
                tokio::time::timeout(std::time::Duration::from_secs(120), channel.recv()).await
            else {
                return;
            };
            if receipt != b"MTPA6" {
                return;
            }
            let transition = self.privacy.gate.write().await;
            if !channel.io_admitted() {
                return;
            }
            let Ok((_, generation)) = self.register_linked_device(&req.joiner) else {
                return;
            };
            self.guard_channel(channel, generation);
            drop(transition);
            let _ = channel.send(b"MTPD6").await;
        }
    }

    /// Export every account-history message we hold (sent + received) as transferable
    /// [`BackfillRecord`]s — for handing to a freshly-linked device. Only entries that
    /// are account `DmEnvelope`s are included (device DMs / channels are skipped). Sent
    /// entries are attributed to our own account; received to the recorded sender.
    pub(in crate::node) fn export_account_backfill(
        &self,
    ) -> Result<Vec<BackfillRecord>, NodeError> {
        let own = self.account_id();
        let mut out = Vec::new();
        let mut bytes = 0usize;
        for kind in [
            super::transcript_repository::SENT,
            super::transcript_repository::RECEIVED,
        ] {
            let mut cursor = None;
            loop {
                let page = if kind == super::transcript_repository::SENT {
                    self.sentlog.lock().expect("sent mutex").header_scan_page(
                        None,
                        cursor,
                        super::transcript_repository::TranscriptPageLimit::default(),
                    )?
                } else {
                    self.received
                        .lock()
                        .expect("received mutex")
                        .header_scan_page(
                            None,
                            cursor,
                            super::transcript_repository::TranscriptPageLimit::default(),
                        )?
                };
                if page.rows.is_empty() {
                    break;
                }
                for header in page.rows {
                    cursor = Some(header.ordinal);
                    if header.logical_id.is_none() {
                        continue;
                    }
                    let cost = 93usize.saturating_add(header.body_bytes).saturating_add(32);
                    if out.len() >= MAX_PAIRING_BACKFILL_RECORDS
                        || bytes.saturating_add(cost) > MAX_PAIRING_BACKFILL_BYTES
                    {
                        return Ok(out);
                    }
                    let (from, wall_clock, plaintext) =
                        if kind == super::transcript_repository::SENT {
                            let Some(row) = self
                                .sentlog
                                .lock()
                                .expect("sent mutex")
                                .row_by_ordinal(header.ordinal)?
                            else {
                                continue;
                            };
                            (own.clone(), row.wall_clock, row.plaintext)
                        } else {
                            let Some(row) = self
                                .received
                                .lock()
                                .expect("received mutex")
                                .row_by_ordinal(header.ordinal)?
                            else {
                                continue;
                            };
                            (row.from, row.wall_clock, row.plaintext)
                        };
                    let Some(env) = DmEnvelope::decode_ref(&plaintext) else {
                        continue;
                    };
                    let other = if env.route.sender_account == own {
                        env.route.recipient_account
                    } else if env.route.recipient_account == own {
                        env.route.sender_account
                    } else {
                        continue;
                    };
                    if env.route.sender_account != from
                        || super::conversation::account_conversation_id(&own, other)
                            != header.conversation
                        || self.recipient_expired(env.body, EventId::new(env.msg_id), wall_clock)
                    {
                        continue;
                    }
                    let event_id = env.msg_id;
                    bytes += cost;
                    out.push(BackfillRecord {
                        conv: *header.conversation.as_bytes(),
                        from,
                        wall_clock,
                        plaintext,
                        event_id,
                    });
                }
            }
        }
        Ok(out)
    }

    /// Import backfilled account history into our received store (used by a freshly
    /// linked device). Each record is keyed by its account conversation id, which is
    /// identical on both devices once they share the account.
    pub(in crate::node) fn import_account_backfill(
        &self,
        records: &[BackfillRecord],
    ) -> Result<(), NodeError> {
        self.import_account_backfill_for_account(&self.account_id(), records)
    }

    pub(super) fn import_account_backfill_for_account(
        &self,
        account_id: &str,
        records: &[BackfillRecord],
    ) -> Result<(), NodeError> {
        self.write_account_backfill(account_id, records, &mut false)
    }

    /// A sealed phone command publishes locally on behalf of a browser which
    /// cannot send native sibling wakes. Ordinary sibling pulls never echo.
    pub(in crate::node) fn publish_phone_history(
        &self,
        records: &[BackfillRecord],
    ) -> Result<(), NodeError> {
        let mut changed = false;
        let result = self.write_account_backfill(&self.account_id(), records, &mut changed);
        // A later I/O failure cannot undo a prefix already made durable.
        if changed {
            self.note_account_local_change();
        }
        result
    }

    fn write_account_backfill(
        &self,
        account_id: &str,
        records: &[BackfillRecord],
        changed: &mut bool,
    ) -> Result<(), NodeError> {
        for r in records {
            let Some(envelope) = DmEnvelope::decode(&r.plaintext) else {
                continue;
            };
            let own = account_id;
            let other = if envelope.route.sender_account == own {
                &envelope.route.recipient_account
            } else if envelope.route.recipient_account == own {
                &envelope.route.sender_account
            } else {
                continue;
            };
            if envelope.route.sender_account != r.from
                || *super::conversation::account_conversation_id(own, other).as_bytes() != r.conv
                || envelope.msg_id != r.event_id
            {
                continue;
            }
            if self.recipient_expired(&envelope.body, EventId::new(r.event_id), r.wall_clock) {
                continue;
            }
            if self.private_dm_message_recalled(other, EventId::new(r.event_id), &r.from)? {
                continue;
            }
            let conversation = ConversationId::new(r.conv);
            if self
                .account_suppression
                .lock()
                .expect("account suppression mutex not poisoned")
                .contains(conversation, EventId::new(envelope.msg_id))?
            {
                continue;
            }
            if self
                .sentlog
                .lock()
                .expect("sent mutex")
                .account_entry(&conversation, envelope.msg_id)?
                .is_some()
            {
                continue;
            }
            let mut received = self.received.lock().expect("received mutex");
            if received
                .account_entry(&conversation, EventId::new(envelope.msg_id))?
                .is_some()
            {
                continue;
            }
            received
                .record_durable(&super::received_log::ReceivedEntry {
                    conversation,
                    from: r.from.clone(),
                    wall_clock: r.wall_clock,
                    plaintext: r.plaintext.clone(),
                    event_id: EventId::new(r.event_id),
                })
                .map_err(NodeError::Log)?;
            *changed = true;
            self.note_account_history_change();
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "pairing_selection_tests.rs"]
mod pairing_selection_tests;

/// Shared wire exchange for authenticated relinking and accountless enrollment.
pub(super) async fn pairing_exchange(
    channel: &mut SecureChannel<TcpStream>,
    joiner: &PublicIdentity,
    peer_public: &PublicIdentity,
    code: &PairingCode,
    history: bool,
    purpose: PairingAccess,
    budget: std::time::Duration,
) -> Result<
    (
        PairingResponse,
        Option<u64>,
        Option<super::AccountAccessSnapshot>,
        Option<super::AccountProfile>,
    ),
    LinkingError,
> {
    let linker_ed = peer_public.ed25519_pub;
    let joiner = joiner.clone();
    let access_required = purpose != PairingAccess::Legacy;
    let tag = if purpose == PairingAccess::Install {
        code.install_tag(&linker_ed, &joiner.ed25519_pub, history)
    } else if access_required {
        code.authenticator_access(&linker_ed, &joiner.ed25519_pub, history)
    } else {
        code.authenticator_metadata(&linker_ed, &joiner.ed25519_pub, history)
    };
    let request = PairingRequest { joiner, tag };
    let bytes = if purpose == PairingAccess::Install {
        request.encode_install(history)
    } else if access_required {
        request.encode_access(history)
    } else {
        request.encode_metadata(history)
    };
    let response = tokio::time::timeout(budget, async {
        channel.send(&bytes).await.map_err(LinkingError::Protocol)?;
        let bytes = zeroize::Zeroizing::new(channel.recv().await.map_err(|error| match error {
            TransportError::Io(ref io) if io.kind() == std::io::ErrorKind::UnexpectedEof => {
                LinkingError::Closed
            }
            error => LinkingError::Protocol(error),
        })?);
        if access_required {
            super::pairing::PairingAccessResponse::receive(channel, &bytes)
                .await
                .map(|r| (r.account, r.created_at_ms, Some(r.access), r.profile))
                .ok_or(LinkingError::InvalidResponse)
        } else {
            PairingResponse::decode_metadata(&bytes)
                .map(|(r, created_at)| (r, created_at, None, None))
                .ok_or(LinkingError::InvalidResponse)
        }
    })
    .await
    .map_err(|_| LinkingError::ResponseTimeout)??;
    Ok(response)
}

pub(super) async fn receive_pairing_backfill(
    channel: &mut SecureChannel<TcpStream>,
    history: bool,
    mut current: impl FnMut() -> bool,
) -> Result<Vec<BackfillRecord>, NodeError> {
    let mut records = Vec::new();
    let mut bytes = 0usize;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    while current() {
        let remaining = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .min(std::time::Duration::from_secs(15));
        let frame = match tokio::time::timeout(remaining, channel.recv()).await {
            Ok(Ok(frame)) => frame,
            _ => break,
        };
        if frame.is_empty() {
            break;
        }
        if !history {
            return Err(NodeError::Channel(
                "unexpected pairing history while history sync is disabled".into(),
            ));
        }
        bytes = bytes.saturating_add(frame.len());
        if records.len() >= MAX_PAIRING_BACKFILL_RECORDS || bytes > MAX_PAIRING_BACKFILL_BYTES {
            return Err(NodeError::Channel("pairing history exceeds limit".into()));
        }
        match BackfillRecord::decode(&frame) {
            Some(record) => records.push(record),
            None => break,
        }
    }
    Ok(records)
}
