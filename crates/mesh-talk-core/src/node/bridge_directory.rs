//! Opt-in introductions through an existing post office. The post office keeps
//! only short-lived, self-authored identity proofs; it never speaks for a peer or
//! learns the peer's LAN address from the directory protocol.

use super::discovery_origin::{
    ORIGIN_LEASE_SECS, OriginConsent, RegistrationOrigin, VerifiedRegistrationOrigin,
};
use crate::discovery::Announce;
use crate::identity::device::{DeviceIdentity, PublicIdentity};
#[cfg(test)]
use crate::postoffice::gateway::GatewayProof;
use crate::transport::MAX_PLAINTEXT;
use bincode::Options;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const REQUEST_V8: &[u8] = b"MTBD8Q";
const RESPONSE_V8: &[u8] = b"MTBD8R";
const LAST_PAGE: u8 = 1;
const REUSE_SESSION: u8 = 2;
const CALL_PENDING: u8 = 4;
pub(crate) const REQUEST_V7: &[u8] = b"MTBD7Q";
const RESPONSE_V7: &[u8] = b"MTBD7R";
// Each reservation is part of the existing listener connection budget.
const MAX_REUSABLE_SESSIONS: usize = 16;
const MAX_SESSION_ROUNDS: usize = 32;
const DIRECTORY_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const DIRECTORY_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_V6: &[u8] = b"MTBD6Q";
const RESPONSE_V6: &[u8] = b"MTBD6R";
const REQUEST_V1: &[u8] = b"MTBD1Q";
const REQUEST_V2: &[u8] = b"MTBD2Q";
const REQUEST_V3: &[u8] = b"MTBD3Q";
const REQUEST_V5: &[u8] = b"MTBD5Q";
const RESPONSE_V5: &[u8] = b"MTBD5R";
pub const MAX_ORIGIN_HOPS: u8 = 16;
const REQUEST_V4: &[u8] = b"MTBD4Q";
const RESPONSE_V4: &[u8] = b"MTBD4R";
const RESPONSE: &[u8] = b"MTBD1R";
const TTL: Duration = crate::discovery::roster::PUBLIC_PRESENCE_TTL;
/// Accept the original deployed wire lease while new registrations use the shorter TTL.
const MAX_WIRE_TTL: Duration = Duration::from_secs(45);
pub(crate) const MAX_MEMBERS: usize = 1024;
pub(crate) const LEGACY_MAX_MEMBERS: usize = 128;

fn unix_seconds_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// An opted-in, self-signed client announcement with the origin relay's fixed
/// expiry. Forwarding cannot refresh that expiry after the client disappears.
#[derive(Clone, Serialize, Deserialize)]
pub struct FederatedPresence {
    pub announce: Announce,
    pub expires_at_secs: u64,
}

/// Versioned metadata; legacy FederatedPresence bytes remain unchanged.
#[derive(Clone, Serialize, Deserialize)]
pub struct FederatedPresenceSource {
    pub presence: FederatedPresence,
    pub origin_hops: Option<u8>,
}

/// Additive envelope; legacy FederatedPresence layouts remain unchanged.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct PresenceWithOrigin<O> {
    pub presence: FederatedPresence,
    pub origin: Option<O>,
    pub origin_hops: Option<u8>,
}

pub(crate) type FederatedPresenceWithOrigin = PresenceWithOrigin<RegistrationOrigin>;
pub(crate) type VerifiedPresence = PresenceWithOrigin<VerifiedRegistrationOrigin>;

impl FederatedPresenceWithOrigin {
    pub(crate) fn verify_origin(self, now: u64) -> VerifiedPresence {
        VerifiedPresence {
            origin: self
                .origin
                .and_then(|origin| origin.into_verified(&self.presence.announce.public(), now)),
            presence: self.presence,
            origin_hops: self.origin_hops,
        }
    }
}

pub(crate) fn origin_request_header() -> &'static [u8] {
    REQUEST_V6
}

/// Default-off registration consent, carried only inside the existing encrypted channel.
pub(crate) fn origin_request(
    identity: &DeviceIdentity,
    office: &PublicIdentity,
    share: bool,
) -> Vec<u8> {
    let unix_now = if share { unix_seconds_now() } else { 0 };
    origin_request_at(identity, office, share, unix_now)
}

pub(crate) fn registration_request(
    header: &[u8],
    identity: &DeviceIdentity,
    office: &PublicIdentity,
    share: bool,
) -> Vec<u8> {
    let mut request = origin_request(identity, office, share);
    request[..REQUEST_V6.len()].copy_from_slice(header);
    request
}

fn origin_request_at(
    identity: &DeviceIdentity,
    office: &PublicIdentity,
    share: bool,
    unix_now: u64,
) -> Vec<u8> {
    let consent = share
        .then(|| OriginConsent::new(identity, office, unix_now.saturating_add(ORIGIN_LEASE_SECS)));
    let mut bytes = REQUEST_V6.to_vec();
    bytes.extend(bincode::serialize(&consent).expect("bounded origin request"));
    bytes
}

/// Both clocks are needed: monotonic aging and exact origin identity across re-queries.
#[derive(Clone)]
pub(crate) struct PresenceDeadline {
    pub expires_at: Instant,
    pub origin_secs: u64,
    pub origin: Option<super::discovery_origin::VerifiedRegistrationOrigin>,
    pub origin_hops: Option<u8>,
}

pub type GatewayRoute = (String, u16);
pub type DirectoryPage = (Vec<Announce>, Option<GatewayRoute>, bool);

fn valid_directory_proof(proof: &Announce) -> bool {
    proof.account_cert.is_some() && proof.valid_presence()
}

fn valid_gateway_route(proofs: &[Announce], gateway: &(String, u16)) -> bool {
    gateway.1 != 0
        && proofs.iter().any(|proof| {
            proof.post_office && proof.user_id == gateway.0 && valid_directory_proof(proof)
        })
}

struct ImportedChanges {
    source: PublicIdentity,
    before: u64,
    through: u64,
}

pub struct BridgeDirectory {
    latest_import: Option<ImportedChanges>,
    pub(crate) calls: super::relay_call::CallDirectory,
    importing_from: Option<PublicIdentity>,
    reuse_slots: Arc<tokio::sync::Semaphore>,
    members: HashMap<String, (Announce, Instant)>,
    origins: HashMap<String, VerifiedRegistrationOrigin>,
    office_name: Option<String>,
    office_public: Option<PublicIdentity>,
    remote_members: HashMap<String, FederatedPresence>,
    remote_hops: HashMap<String, u8>,
    #[cfg(test)]
    gateway: Option<Arc<Mutex<Option<GatewayProof>>>>,
    changes: tokio::sync::watch::Sender<u64>,
}

impl Default for BridgeDirectory {
    fn default() -> Self {
        Self {
            members: HashMap::new(),
            reuse_slots: Arc::new(tokio::sync::Semaphore::new(MAX_REUSABLE_SESSIONS)),
            origins: HashMap::new(),
            office_name: None,
            office_public: None,
            remote_members: HashMap::new(),
            remote_hops: HashMap::new(),
            #[cfg(test)]
            gateway: None,
            changes: tokio::sync::watch::channel(0).0,
            latest_import: None,
            calls: Default::default(),
            importing_from: None,
        }
    }
}

impl BridgeDirectory {
    #[cfg(test)]
    pub(crate) fn with_gateway(gateway: Arc<Mutex<Option<GatewayProof>>>) -> Self {
        Self {
            gateway: Some(gateway),
            ..Self::default()
        }
    }

    pub(crate) fn set_office_public(&mut self, public: PublicIdentity) {
        self.office_public = Some(public);
    }

    pub(crate) fn set_office_name(&mut self, name: &str) {
        self.office_name = super::discovery_origin::valid_name(name).then(|| name.to_owned());
    }

    fn request_origin(
        &self,
        request: &[u8],
        participant: &PublicIdentity,
        office: Option<&DeviceIdentity>,
        unix_now: u64,
    ) -> Result<Option<VerifiedRegistrationOrigin>, ()> {
        let Some(body) = origin_body(request) else {
            return Ok(None);
        };
        let consent = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_PLAINTEXT as u64)
            .reject_trailing_bytes()
            .deserialize::<Option<OriginConsent>>(body)
            .map_err(|_| ())?;
        let (Some(consent), Some(office), Some(name)) =
            (consent, office, self.office_name.as_deref())
        else {
            return Ok(None);
        };
        let origin = RegistrationOrigin::new(office, name, consent).ok_or(())?;
        origin
            .into_verified(participant, unix_now)
            .map(Some)
            .ok_or(())
    }

    fn commit_origin(
        &mut self,
        id: &str,
        office: Option<&DeviceIdentity>,
        origin: Option<VerifiedRegistrationOrigin>,
    ) {
        let Some(office) = office else { return };
        let public = office.public();
        if let Some(origin) = origin {
            self.origins.insert(id.to_owned(), origin);
        } else if self.origins.get(id).is_some_and(|old| old.is_from(&public)) {
            // A local opt-out can withdraw only this office's own attestation.
            self.origins.remove(id);
        }
        self.set_office_public(public);
    }

    #[cfg(test)]
    pub(crate) fn apply_origin_request(
        &mut self,
        request: &[u8],
        participant: &PublicIdentity,
        office: Option<&DeviceIdentity>,
        unix_now: u64,
    ) -> bool {
        let Ok(origin) = self.request_origin(request, participant, office, unix_now) else {
            return false;
        };
        let id = participant.user_id();
        if !self.members.contains_key(&id) {
            return false;
        }
        self.commit_origin(&id, office, origin);
        true
    }

    pub(crate) fn export_with_origins(
        &self,
        now: Instant,
        unix_now: u64,
    ) -> Vec<FederatedPresenceWithOrigin> {
        self.export_presence_sources(now, unix_now)
            .into_iter()
            .map(|routed| {
                let presence = routed.presence;
                let origin_hops = routed.origin_hops;
                let origin = self
                    .origins
                    .get(&presence.announce.user_id)
                    .and_then(|origin| origin.current_for(&presence.announce.public(), unix_now))
                    .cloned();
                FederatedPresenceWithOrigin {
                    presence,
                    origin_hops,
                    origin,
                }
            })
            .collect()
    }

    #[cfg(test)]
    fn import_with_origins(&mut self, entries: &[FederatedPresenceWithOrigin], unix_now: u64) {
        let verified: Vec<_> = entries
            .iter()
            .cloned()
            .map(|entry| entry.verify_origin(unix_now))
            .collect();
        self.import_verified_origins(&verified, unix_now);
    }

    pub(crate) fn import_verified_origins(&mut self, entries: &[VerifiedPresence], unix_now: u64) {
        // Complete the presence merge before resolving overlapping routes. A valid
        // origin alone cannot admit a participant or extend a presence lease.
        self.import_presence(
            entries
                .iter()
                .map(|entry| (&entry.presence, entry.origin_hops)),
            unix_now,
        );
        for entry in entries.iter().take(MAX_MEMBERS) {
            let Some(verified) = &entry.origin else {
                continue;
            };
            let participant = entry.presence.announce.public();
            let Some(origin) = verified.current_for(&participant, unix_now) else {
                continue;
            };
            let id = &entry.presence.announce.user_id;
            let known_participant = self
                .members
                .get(id)
                .is_some_and(|(local, _)| local.public() == participant)
                || self.remote_members.get(id).is_some_and(|stored| {
                    stored.expires_at_secs == entry.presence.expires_at_secs
                        && stored.announce.public() == participant
                });
            if !known_participant
                || entry.presence.announce.post_office
                || entry.presence.expires_at_secs <= unix_now
                || entry.presence.expires_at_secs > unix_now.saturating_add(MAX_WIRE_TTL.as_secs())
                || !valid_directory_proof(&entry.presence.announce)
            {
                continue;
            }
            // Our own attestations are created only by the live consent path,
            // never resurrected from a federation loop after local withdrawal.
            if self
                .office_public
                .as_ref()
                .is_some_and(|office| origin.is_from(office))
            {
                continue;
            }
            // Preserve valid independent evidence through locally refreshed routes
            // and unsigned omissions. Only an original fixed lease bounds copies.
            if self.origins.get(id) == Some(verified) {
                continue;
            }
            let replace = self
                .origins
                .get(id)
                .and_then(|old| old.current_for(&participant, unix_now))
                .is_none_or(|old| {
                    origin.expires_at_secs() > old.expires_at_secs()
                        || (origin.expires_at_secs() == old.expires_at_secs()
                            && origin.office_user_id() <= old.office_user_id())
                });
            if replace {
                self.origins.insert(id.clone(), verified.clone());
                self.changes
                    .send_modify(|generation| *generation = generation.wrapping_add(1));
            }
        }
        self.origins
            .retain(|_, origin| origin.expires_at_secs() > unix_now);
    }

    // The directory mutex covers both the commit and its attribution. Keep only
    // the latest contiguous run; older or mixed changes need normal fanout.
    pub(crate) fn import_from(&mut self, source: &PublicIdentity, import: impl FnOnce(&mut Self)) {
        let before = *self.changes.borrow();
        self.importing_from = Some(source.clone());
        import(self);
        self.importing_from = None;
        let through = *self.changes.borrow();
        if through == before {
            return;
        }
        if let Some(previous) = &mut self.latest_import
            && previous.through == before
            && previous.source == *source
            && through > before
        {
            previous.through = through;
        } else {
            self.latest_import = Some(ImportedChanges {
                source: source.clone(),
                before,
                through,
            });
        }
    }

    pub(crate) fn sole_import_source(&self, before: u64, through: u64) -> Option<PublicIdentity> {
        self.latest_import
            .as_ref()
            .filter(|run| before < through && before >= run.before && through <= run.through)
            .map(|run| run.source.clone())
    }

    pub fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// The caller's Noise-authenticated presence is the only admissible proof.
    /// A request body cannot nominate an identity or an address on its behalf.
    #[cfg(test)]
    pub fn register(
        &mut self,
        public: &PublicIdentity,
        presence: Option<&Announce>,
        publicly_visible: bool,
        now: Instant,
    ) -> Option<Vec<Announce>> {
        self.register_with_origin(public, presence, publicly_visible, now, None, None)
    }

    fn register_with_origin(
        &mut self,
        public: &PublicIdentity,
        presence: Option<&Announce>,
        publicly_visible: bool,
        now: Instant,
        office: Option<&DeviceIdentity>,
        origin: Option<VerifiedRegistrationOrigin>,
    ) -> Option<Vec<Announce>> {
        let unix_now = unix_seconds_now();
        self.members
            .retain(|_, (_, seen)| now.saturating_duration_since(*seen) < TTL);
        self.remote_members
            .retain(|_, proof| proof.expires_at_secs > unix_now);
        let proof = presence.filter(|proof| {
            publicly_visible
                && !proof.post_office
                && valid_directory_proof(proof)
                && proof.public() == *public
        })?;
        if self.members.len() >= MAX_MEMBERS && !self.members.contains_key(&proof.user_id) {
            return None;
        }
        self.origins
            .retain(|_, origin| origin.expires_at_secs() > unix_now);
        self.members
            .insert(proof.user_id.clone(), (proof.clone(), now));
        self.commit_origin(&proof.user_id, office, origin);
        // A fresh origin registration renews its lease and must reach other relays.
        self.changes
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        let mut proofs: Vec<_> = self
            .members
            .iter()
            .filter(|(id, _)| *id != &proof.user_id)
            .map(|(_, (proof, _))| proof.clone())
            .collect();
        proofs.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        let mut remote = self
            .remote_members
            .values()
            .filter(|remote| {
                remote.announce.user_id != proof.user_id
                    && !self.members.contains_key(&remote.announce.user_id)
            })
            .map(|remote| remote.announce.clone())
            .collect::<Vec<_>>();
        remote.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        proofs.extend(remote);
        proofs.truncate(MAX_MEMBERS.saturating_sub(1));
        #[cfg(test)]
        if let Some(gateway) = &self.gateway
            && let Some(remote) = gateway
                .lock()
                .expect("gateway proof lock not poisoned")
                .clone()
            && remote.announce.post_office
            && valid_directory_proof(&remote.announce)
        {
            proofs.push(remote.announce);
        }
        Some(proofs)
    }

    pub(crate) fn call_request(
        &mut self,
        bytes: &[u8],
        peer: &PublicIdentity,
        authorized_office: bool,
    ) -> super::relay_call::Outcome {
        let now = Instant::now();
        let local_sender = self
            .members
            .get(&peer.user_id())
            .is_some_and(|(proof, seen)| {
                proof.public() == *peer && now.saturating_duration_since(*seen) < TTL
            });
        self.calls.handle(
            bytes,
            peer,
            local_sender,
            authorized_office,
            now,
            unix_seconds_now(),
        )
    }

    #[cfg(not(test))]
    fn gateway_route(&self) -> Option<GatewayRoute> {
        None
    }

    #[cfg(test)]
    fn gateway_route(&self) -> Option<(String, u16)> {
        let proof = self.gateway.as_ref()?.lock().ok()?.clone()?;
        (proof.announce.post_office
            && valid_directory_proof(&proof.announce)
            && proof.proxy_port != 0)
            .then_some((proof.announce.user_id, proof.proxy_port))
    }

    fn live_local_presence(&self, now: Instant) -> impl Iterator<Item = (&Announce, u64)> {
        self.members.values().filter_map(move |(announce, seen)| {
            let age = now.saturating_duration_since(*seen).as_secs();
            (age < TTL.as_secs() && !announce.post_office).then(|| (announce, TTL.as_secs() - age))
        })
    }

    fn live_remote_presence(&self, unix_now: u64) -> impl Iterator<Item = &FederatedPresence> {
        self.remote_members.values().filter(move |entry| {
            entry.expires_at_secs > unix_now && !self.members.contains_key(&entry.announce.user_id)
        })
    }

    pub(crate) fn has_live_presence(&self, now: Instant, unix_now: u64) -> bool {
        self.live_local_presence(now).next().is_some()
            || self.live_remote_presence(unix_now).next().is_some()
    }

    pub fn export_federated(&self, now: Instant, unix_now: u64) -> Vec<FederatedPresence> {
        let mut proofs = self
            .live_local_presence(now)
            .map(|(announce, remaining)| FederatedPresence {
                announce: announce.clone(),
                expires_at_secs: unix_now.saturating_add(remaining),
            })
            .collect::<Vec<_>>();
        proofs.sort_by(|a, b| a.announce.user_id.cmp(&b.announce.user_id));
        let mut remote = self
            .live_remote_presence(unix_now)
            .cloned()
            .collect::<Vec<_>>();
        remote.sort_by(|a, b| a.announce.user_id.cmp(&b.announce.user_id));
        proofs.extend(remote);
        proofs.truncate(MAX_MEMBERS);
        proofs
    }

    pub fn export_presence_sources(
        &self,
        now: Instant,
        unix_now: u64,
    ) -> Vec<FederatedPresenceSource> {
        self.export_federated(now, unix_now)
            .into_iter()
            .map(|presence| {
                let origin_hops = if self
                    .members
                    .get(&presence.announce.user_id)
                    .is_some_and(|(_, seen)| now.saturating_duration_since(*seen) < TTL)
                {
                    Some(0)
                } else {
                    self.remote_hops.get(&presence.announce.user_id).copied()
                };
                FederatedPresenceSource {
                    presence,
                    origin_hops,
                }
            })
            .collect()
    }

    pub fn import_presence_sources(&mut self, entries: &[FederatedPresenceSource], unix_now: u64) {
        self.import_presence(
            entries
                .iter()
                .map(|entry| (&entry.presence, entry.origin_hops)),
            unix_now,
        );
    }

    pub fn import_federated(&mut self, proofs: &[FederatedPresence], unix_now: u64) {
        self.import_presence(proofs.iter().map(|proof| (proof, None)), unix_now);
    }

    fn import_presence<'a>(
        &mut self,
        entries: impl Iterator<Item = (&'a FederatedPresence, Option<u8>)>,
        unix_now: u64,
    ) {
        self.remote_members
            .retain(|_, proof| proof.expires_at_secs > unix_now);
        self.remote_hops
            .retain(|id, _| self.remote_members.contains_key(id));
        let mut changed = false;
        for (proof, hops) in entries.take(MAX_MEMBERS) {
            let id = &proof.announce.user_id;
            if proof.announce.post_office
                || !valid_directory_proof(&proof.announce)
                || proof.expires_at_secs <= unix_now
                || proof.expires_at_secs > unix_now.saturating_add(MAX_WIRE_TTL.as_secs())
                || self.members.contains_key(id)
            {
                continue;
            }
            if matches!(hops, Some(0 | 1))
                && let Some(source) = &self.importing_from
            {
                self.calls.note_origin(
                    &proof.announce.public(),
                    source,
                    proof.expires_at_secs,
                    unix_now,
                    hops == Some(1),
                );
            }
            let distance = hops
                .and_then(|h| h.checked_add(1))
                .filter(|h| *h <= MAX_ORIGIN_HOPS);
            if let Some(old) = self.remote_members.get(id) {
                if old.expires_at_secs > proof.expires_at_secs {
                    continue;
                }
                if old.expires_at_secs == proof.expires_at_secs {
                    if old.announce.public() == proof.announce.public()
                        && let Some(distance) = distance
                        && self.remote_hops.get(id).is_none_or(|old| distance < *old)
                    {
                        self.remote_hops.insert(id.clone(), distance);
                        changed = true;
                    }
                    continue;
                }
            } else if self.remote_members.len() >= MAX_MEMBERS {
                continue;
            }
            self.remote_members.insert(id.clone(), proof.clone());
            if let Some(distance) = distance {
                self.remote_hops.insert(id.clone(), distance);
            } else {
                self.remote_hops.remove(id);
            }
            changed = true;
        }
        if changed {
            self.changes
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
    }
}

fn origin_body(request: &[u8]) -> Option<&[u8]> {
    request
        .strip_prefix(REQUEST_V8)
        .or_else(|| request.strip_prefix(REQUEST_V7))
        .or_else(|| request.strip_prefix(REQUEST_V6))
}

/// V7 grants reuse through its response version. V8 puts reuse and pending-call
/// hints on the final snapshot page so it can still grant receive capability
/// when the process-wide socket reservation is unavailable.
pub(crate) async fn serve<IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    channel: &mut crate::transport::SecureChannel<IO>,
    directory: &Arc<Mutex<BridgeDirectory>>,
    first: &[u8],
    signer: Option<&DeviceIdentity>,
) -> Result<(), crate::transport::TransportError> {
    let reservation = if first.starts_with(REQUEST_V7) || first.starts_with(REQUEST_V8) {
        directory
            .lock()
            .expect("directory lock")
            .reuse_slots
            .clone()
            .try_acquire_owned()
            .ok()
    } else {
        None
    };
    let mut request = first.to_vec();
    for round in 1..=MAX_SESSION_ROUNDS {
        let retain = reservation.is_some() && round < MAX_SESSION_ROUNDS;
        if request.starts_with(REQUEST_V7) && !retain {
            request[..REQUEST_V7.len()].copy_from_slice(REQUEST_V6);
        }
        let pages = {
            let mut directory = directory.lock().expect("directory lock");
            let Ok(origin) = directory.request_origin(
                &request,
                channel.peer_identity(),
                signer,
                unix_seconds_now(),
            ) else {
                return Ok(());
            };
            directory
                .register_with_origin(
                    channel.peer_identity(),
                    channel.peer_announcement(),
                    channel.peer_publicly_visible(),
                    Instant::now(),
                    signer,
                    origin,
                )
                .and_then(|peers| {
                    let enabled = request.starts_with(REQUEST_V8);
                    let now = Instant::now();
                    directory
                        .calls
                        .register(channel.peer_identity(), enabled, now);
                    let mut pages = directory.encode_snapshot(&request, &peers)?;
                    if enabled {
                        let flags = &mut pages.last_mut()?[RESPONSE_V8.len()];
                        if retain {
                            *flags |= REUSE_SESSION;
                        }
                        if directory.calls.pending(channel.peer_identity(), now) {
                            *flags |= CALL_PENDING;
                        }
                    }
                    Some(pages)
                })
        };
        let Some(pages) = pages else { return Ok(()) };
        tokio::time::timeout(DIRECTORY_RESPONSE_TIMEOUT, async {
            for page in pages {
                channel.send(&page).await?;
            }
            Ok::<_, crate::transport::TransportError>(())
        })
        .await
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??;
        if !retain {
            break;
        }
        match tokio::time::timeout(DIRECTORY_IDLE_TIMEOUT, channel.recv()).await {
            Ok(Ok(next))
                if (next.starts_with(REQUEST_V7) || next.starts_with(REQUEST_V8))
                    && is_request(&next) =>
            {
                request = next
            }
            _ => break,
        }
    }
    Ok(())
}

pub fn is_request(bytes: &[u8]) -> bool {
    bytes == REQUEST_V1
        || bytes == REQUEST_V2
        || bytes == REQUEST_V3
        || bytes == REQUEST_V4
        || bytes == REQUEST_V5
        || (origin_body(bytes).is_some() && bytes.len() <= MAX_PLAINTEXT)
}

pub fn provenance_request() -> &'static [u8] {
    REQUEST_V5
}

/// Existing directory introductions with original expiry metadata, explicitly negotiated.
pub fn freshness_request() -> &'static [u8] {
    REQUEST_V4
}

impl BridgeDirectory {
    pub(crate) fn encode_snapshot(
        &self,
        request: &[u8],
        proofs: &[Announce],
    ) -> Option<Vec<Vec<u8>>> {
        if origin_body(request).is_some() {
            let now = unix_seconds_now();
            let entries: HashMap<_, _> = self
                .export_with_origins(Instant::now(), now)
                .into_iter()
                .map(|entry| (entry.presence.announce.user_id.clone(), entry))
                .collect();
            let gateway = self.gateway_route();
            let header = if request.starts_with(REQUEST_V8) {
                RESPONSE_V8
            } else if request.starts_with(REQUEST_V7) {
                RESPONSE_V7
            } else {
                RESPONSE_V6
            };
            return encode_pages(proofs, header, gateway.as_ref(), |bytes, proof| {
                if let Some(entry) = entries.get(&proof.user_id) {
                    bincode::serialize_into(bytes, entry)
                } else {
                    bincode::serialize_into(
                        bytes,
                        &FederatedPresenceWithOrigin {
                            presence: FederatedPresence {
                                announce: proof.clone(),
                                expires_at_secs: now,
                            },
                            origin: None,
                            origin_hops: None,
                        },
                    )
                }
            });
        }
        if request == REQUEST_V5 {
            let now = unix_seconds_now();
            let metadata: HashMap<_, _> = self
                .export_presence_sources(Instant::now(), now)
                .into_iter()
                .map(|p| (p.presence.announce.user_id.clone(), p))
                .collect();
            let gateway = self.gateway_route();
            return encode_pages(proofs, RESPONSE_V5, gateway.as_ref(), |bytes, proof| {
                if let Some(entry) = metadata.get(&proof.user_id) {
                    bincode::serialize_into(bytes, entry)
                } else {
                    bincode::serialize_into(
                        bytes,
                        &FederatedPresenceSource {
                            presence: FederatedPresence {
                                announce: proof.clone(),
                                expires_at_secs: now,
                            },
                            origin_hops: None,
                        },
                    )
                }
            });
        }
        if request != REQUEST_V4 {
            return encode_for_request(request, proofs, self.gateway_route());
        }
        let now = unix_seconds_now();
        let expiry: HashMap<_, _> = self
            .export_federated(Instant::now(), now)
            .into_iter()
            .map(|p| (p.announce.user_id, p.expires_at_secs))
            .collect();
        let gateway = self.gateway_route();
        encode_pages(proofs, RESPONSE_V4, gateway.as_ref(), |bytes, proof| {
            let deadline = expiry.get(&proof.user_id).copied().unwrap_or(now);
            bincode::serialize_into(bytes, &(proof, deadline))
        })
    }
}

pub fn request() -> &'static [u8] {
    REQUEST_V3
}

pub fn gateway_request() -> &'static [u8] {
    REQUEST_V2
}

/// Old decoders admit at most 128 entries across the complete snapshot.
/// Keep their frames unchanged while modern requests explicitly opt into 1024.
pub(crate) fn encode_for_request(
    request: &[u8],
    proofs: &[Announce],
    gateway: Option<GatewayRoute>,
) -> Option<Vec<Vec<u8>>> {
    let limit = if request == REQUEST_V3 {
        MAX_MEMBERS
    } else {
        LEGACY_MAX_MEMBERS
    };
    let mut selected: Vec<_> = proofs
        .iter()
        .filter(|p| !p.post_office)
        .take(limit)
        .cloned()
        .collect();
    let gateway_proof = gateway
        .as_ref()
        .and_then(|(id, _)| proofs.iter().find(|p| p.post_office && p.user_id == *id));
    if let Some(proof) = gateway_proof {
        selected.truncate(limit - 1);
        selected.push(proof.clone());
    }
    if request == REQUEST_V1 {
        encode_response(&selected)
    } else {
        encode_response_with_gateway(&selected, gateway.filter(|_| gateway_proof.is_some()))
    }
}

pub fn legacy_request() -> &'static [u8] {
    REQUEST_V1
}

pub fn encode_response(proofs: &[Announce]) -> Option<Vec<Vec<u8>>> {
    encode_pages(proofs, RESPONSE, None, |bytes, proof| {
        bincode::serialize_into(bytes, proof)
    })
}

const RESPONSE_V2: &[u8] = b"MTBD2R";

pub fn encode_response_with_gateway(
    proofs: &[Announce],
    gateway: Option<(String, u16)>,
) -> Option<Vec<Vec<u8>>> {
    if gateway
        .as_ref()
        .is_some_and(|route| !valid_gateway_route(proofs, route))
    {
        return None;
    }
    encode_pages(proofs, RESPONSE_V2, gateway.as_ref(), |bytes, proof| {
        bincode::serialize_into(bytes, proof)
    })
}

fn encode_pages(
    proofs: &[Announce],
    header: &[u8],
    gateway: Option<&GatewayRoute>,
    mut encode_entry: impl FnMut(&mut Vec<u8>, &Announce) -> bincode::Result<()>,
) -> Option<Vec<Vec<u8>>> {
    let mut ordered: Vec<_> = proofs
        .iter()
        .filter(|proof| valid_directory_proof(proof))
        .collect();
    ordered.sort_by(|a, b| a.user_id.cmp(&b.user_id));

    // All versions use fixed-int bincode: a u64 row count followed by the
    // concatenated entries. V2 and later append the page-local optional route.
    let mut prefix = header.to_vec();
    prefix.push(0);
    let count_offset = prefix.len();
    prefix.extend(0u64.to_le_bytes());
    let no_route: &[u8] = if header == RESPONSE { &[] } else { &[0] };
    let route = bincode::serialize(&gateway).ok()?;
    let mut pages = Vec::new();
    let mut page = prefix.clone();
    let mut count = 0u64;
    let mut suffix = no_route;
    let mut entry = Vec::new();
    for proof in ordered {
        entry.clear();
        encode_entry(&mut entry, proof).ok()?;
        let carries_route = gateway.is_some_and(|(id, _)| *id == proof.user_id);
        let candidate_suffix = if carries_route {
            route.as_slice()
        } else {
            suffix
        };
        if page.len() + entry.len() + candidate_suffix.len() > MAX_PLAINTEXT {
            if count == 0 {
                return None;
            }
            page[count_offset..prefix.len()].copy_from_slice(&count.to_le_bytes());
            page.extend_from_slice(suffix);
            pages.push(page);
            page = prefix.clone();
            count = 0;
            suffix = no_route;
        }
        if carries_route {
            suffix = &route;
        }
        if page.len() + entry.len() + suffix.len() > MAX_PLAINTEXT {
            return None;
        }
        page.extend_from_slice(&entry);
        count += 1;
    }
    page[header.len()] = 1;
    page[count_offset..prefix.len()].copy_from_slice(&count.to_le_bytes());
    page.extend_from_slice(suffix);
    pages.push(page);
    Some(pages)
}

#[cfg(test)]
fn frame_v2(proofs: &[Announce], gateway: Option<&(String, u16)>, last: bool) -> Option<Vec<u8>> {
    let mut bytes = Vec::from(RESPONSE_V2);
    bytes.push(u8::from(last));
    bytes.extend_from_slice(&bincode::serialize(&(proofs, gateway)).ok()?);
    (bytes.len() <= MAX_PLAINTEXT).then_some(bytes)
}

pub fn decode_response_with_gateway(bytes: &[u8]) -> Option<DirectoryPage> {
    let body = bytes.strip_prefix(RESPONSE_V2)?;
    if bytes.len() > MAX_PLAINTEXT || body.is_empty() || body[0] > 1 {
        return None;
    }
    let (proofs, gateway): (Vec<Announce>, Option<(String, u16)>) = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_PLAINTEXT as u64)
        .reject_trailing_bytes()
        .deserialize(&body[1..])
        .ok()?;
    if proofs.len() > MAX_MEMBERS
        || proofs.iter().any(|proof| !valid_directory_proof(proof))
        || gateway
            .as_ref()
            .is_some_and(|route| !valid_gateway_route(&proofs, route))
    {
        return None;
    }
    Some((proofs, gateway, body[0] == 1))
}

pub fn decode_response(bytes: &[u8]) -> Option<(Vec<Announce>, bool)> {
    let body = bytes.strip_prefix(RESPONSE)?;
    if bytes.len() > MAX_PLAINTEXT || body.is_empty() || body[0] > 1 {
        return None;
    }
    let last = body[0] == 1;
    let proofs: Vec<Announce> = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_PLAINTEXT as u64)
        .reject_trailing_bytes()
        .deserialize(&body[1..])
        .ok()?;
    (proofs.len() <= MAX_MEMBERS && proofs.iter().all(valid_directory_proof))
        .then_some((proofs, last))
}

/// A validated, bounded response from one authenticated relay query.
pub(crate) type DirectorySnapshot = (Vec<Announce>, Option<GatewayRoute>);

pub(crate) enum DirectoryProgress {
    More,
    Complete(DirectorySnapshot),
}

pub(crate) struct DirectoryResponse {
    relay_public: PublicIdentity,
    proofs: Vec<Announce>,
    gateway: Option<GatewayRoute>,
    finished: bool,
    pub(crate) expiries: HashMap<String, PresenceDeadline>,
    freshness_version: Option<u8>,
    final_flags: u8,
}

impl DirectoryResponse {
    pub(crate) fn new(relay_public: PublicIdentity) -> Self {
        Self {
            relay_public,
            proofs: Vec::new(),
            gateway: None,
            finished: false,
            expiries: HashMap::new(),
            freshness_version: None,
            final_flags: 0,
        }
    }

    pub(crate) fn negotiated_reuse(&self) -> bool {
        self.finished
            && (self.freshness_version == Some(7) || self.final_flags & REUSE_SESSION != 0)
    }

    pub(crate) fn supports_calls(&self) -> bool {
        self.finished && self.freshness_version == Some(8)
    }

    pub(crate) fn calls_pending(&self) -> bool {
        self.finished && self.final_flags & CALL_PENDING != 0
    }

    pub(crate) fn add_page(&mut self, bytes: &[u8]) -> Option<DirectoryProgress> {
        if self.finished {
            return None;
        }
        let version = if bytes.starts_with(RESPONSE_V8) {
            8
        } else if bytes.starts_with(RESPONSE_V7) {
            7
        } else if bytes.starts_with(RESPONSE_V6) {
            6
        } else if bytes.starts_with(RESPONSE_V5) {
            5
        } else if bytes.starts_with(RESPONSE_V4) {
            4
        } else {
            1
        };
        let fresh = version >= 4;
        if self.freshness_version.is_some_and(|old| old != version) {
            return None;
        }
        self.freshness_version = Some(version);
        let decoded = if fresh {
            let body = bytes.strip_prefix(if version == 8 {
                RESPONSE_V8
            } else if version == 7 {
                RESPONSE_V7
            } else if version == 6 {
                RESPONSE_V6
            } else if version == 5 {
                RESPONSE_V5
            } else {
                RESPONSE_V4
            })?;
            let flags = *body.first()?;
            let allowed = if version == 8 {
                LAST_PAGE | REUSE_SESSION | CALL_PENDING
            } else {
                LAST_PAGE
            };
            if bytes.len() > MAX_PLAINTEXT
                || flags & !allowed != 0
                || (flags != 0 && flags & LAST_PAGE == 0)
            {
                return None;
            }
            self.final_flags = flags;
            let codec = || {
                bincode::DefaultOptions::new()
                    .with_fixint_encoding()
                    .with_limit(MAX_PLAINTEXT as u64)
                    .reject_trailing_bytes()
            };
            let (entries, route): (Vec<FederatedPresenceWithOrigin>, Option<GatewayRoute>) =
                if version >= 6 {
                    codec().deserialize(&body[1..]).ok()?
                } else if version == 5 {
                    let (entries, route): (Vec<FederatedPresenceSource>, Option<GatewayRoute>) =
                        codec().deserialize(&body[1..]).ok()?;
                    (
                        entries
                            .into_iter()
                            .map(|entry| FederatedPresenceWithOrigin {
                                presence: entry.presence,
                                origin_hops: entry.origin_hops,
                                origin: None,
                            })
                            .collect(),
                        route,
                    )
                } else {
                    let (entries, route): (Vec<FederatedPresence>, Option<GatewayRoute>) =
                        codec().deserialize(&body[1..]).ok()?;
                    (
                        entries
                            .into_iter()
                            .map(|presence| FederatedPresenceWithOrigin {
                                presence,
                                origin: None,
                                origin_hops: None,
                            })
                            .collect(),
                        route,
                    )
                };
            if entries.len() > MAX_MEMBERS
                || entries.iter().any(|p| {
                    !valid_directory_proof(&p.presence.announce)
                        || p.origin_hops.is_some_and(|h| h > MAX_ORIGIN_HOPS)
                })
            {
                return None;
            }
            let now = unix_seconds_now();
            let mut page = Vec::new();
            for wrapped in entries {
                let entry = wrapped.presence;
                // Optional origin cannot invalidate independently signed presence.
                let origin = wrapped
                    .origin
                    .and_then(|origin| origin.into_verified(&entry.announce.public(), now));
                if !entry.announce.post_office
                    && entry.expires_at_secs > now
                    && entry.expires_at_secs <= now.saturating_add(MAX_WIRE_TTL.as_secs())
                {
                    self.expiries.insert(
                        entry.announce.user_id.clone(),
                        PresenceDeadline {
                            expires_at: Instant::now()
                                + Duration::from_secs(entry.expires_at_secs - now),
                            origin_secs: entry.expires_at_secs,
                            origin,
                            origin_hops: wrapped.origin_hops,
                        },
                    );
                }
                page.push(entry.announce);
            }
            if route
                .as_ref()
                .is_some_and(|route| !valid_gateway_route(&page, route))
            {
                return None;
            }
            Some((page, route, flags & LAST_PAGE != 0))
        } else {
            None
        };
        let (page, route, last) = decoded
            .or_else(|| decode_response_with_gateway(bytes))
            .or_else(|| {
                decode_response(bytes).map(|(page, last)| {
                    let route = page
                        .iter()
                        .find(|proof| proof.post_office && proof.public() != self.relay_public)
                        .map(|proof| (proof.user_id.clone(), proof.tcp_port));
                    (page, route, last)
                })
            })?;
        if self.gateway.is_some() && route.is_some() && self.gateway != route {
            return None;
        }
        self.gateway = route.or(self.gateway.take());
        self.proofs.extend(page);
        if self.proofs.len() > MAX_MEMBERS {
            return None;
        }
        if last {
            self.finished = true;
            Some(DirectoryProgress::Complete((
                std::mem::take(&mut self.proofs),
                self.gateway.take(),
            )))
        } else {
            Some(DirectoryProgress::More)
        }
    }
}

#[cfg(test)]
mod tests;
