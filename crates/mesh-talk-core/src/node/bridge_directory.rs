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
mod tests {
    use super::*;
    use crate::identity::account::Account;
    use crate::identity::device::DeviceIdentity;

    #[tokio::test]
    async fn negotiated_directory_releases_after_round_limit_and_serves_one_shot_at_capacity() {
        use crate::transport::SecureChannel;
        let directory = Arc::new(Mutex::new(BridgeDirectory::default()));
        let slots = directory.lock().unwrap().reuse_slots.clone();
        let user = DeviceIdentity::generate();
        let office = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&user, &Account::generate(), "participant", 47474);
        for saturated in [false, true] {
            let held = saturated.then(|| {
                slots
                    .clone()
                    .try_acquire_many_owned(MAX_REUSABLE_SESSIONS as u32)
                    .unwrap()
            });
            let (client, server) = tokio::io::duplex(65536);
            let office_key = office.public();
            let (client, server) = tokio::join!(
                SecureChannel::connect_with_presence(
                    client,
                    &user,
                    Some(&office_key),
                    Some(&proof)
                ),
                SecureChannel::accept(server, &office)
            );
            let mut client = client.unwrap();
            let mut server = server.unwrap();
            let request = registration_request(REQUEST_V7, &user, &office_key, false);
            let serving = async {
                let first = server.recv().await.unwrap();
                serve(&mut server, &directory, &first, Some(&office))
                    .await
                    .unwrap();
                drop(server);
            };
            let querying = async {
                let rounds = if saturated { 1 } else { MAX_SESSION_ROUNDS };
                for round in 1..=rounds {
                    client.send(&request).await.unwrap();
                    let mut snapshot = DirectoryResponse::new(office_key.clone());
                    assert!(matches!(
                        snapshot.add_page(&client.recv().await.unwrap()),
                        Some(DirectoryProgress::Complete(_))
                    ));
                    assert_eq!(snapshot.negotiated_reuse(), round < rounds);
                }
                assert!(client.recv().await.is_err());
            };
            tokio::join!(serving, querying);
            drop(held);
            assert_eq!(slots.available_permits(), MAX_REUSABLE_SESSIONS);
        }
    }

    #[tokio::test]
    async fn rejected_directory_registration_preserves_presence_origin_and_generation() {
        use crate::transport::SecureChannel;
        let directory = Arc::new(Mutex::new(BridgeDirectory::default()));
        directory.lock().unwrap().set_office_name("Office");
        let user = DeviceIdentity::generate();
        let office = DeviceIdentity::generate();
        let office_key = office.public();
        let proof = Announce::new_with_account(&user, &Account::generate(), "participant", 47474);
        let malformed = [REQUEST_V6, &[0, 0]].concat();
        let wrong_user = origin_request(&DeviceIdentity::generate(), &office_key, true);
        let mut previous_seen = None;
        let mut previous_origin = None;
        for (round, request) in [
            malformed.clone(),
            origin_request(&user, &office_key, true),
            malformed,
            wrong_user,
            origin_request(&user, &office_key, false),
        ]
        .into_iter()
        .enumerate()
        {
            let (outgoing, incoming) = tokio::io::duplex(MAX_PLAINTEXT * 2);
            let (client, server) = tokio::join!(
                SecureChannel::connect_with_presence(
                    outgoing,
                    &user,
                    Some(&office_key),
                    Some(&proof)
                ),
                SecureChannel::accept(incoming, &office)
            );
            let mut client = client.unwrap();
            let mut server = server.unwrap();
            client.send(&request).await.unwrap();
            let first = server.recv().await.unwrap();
            serve(&mut server, &directory, &first, Some(&office))
                .await
                .unwrap();
            drop(server);
            let accepted = round == 1 || round == 4;
            assert_eq!(client.recv().await.is_ok(), accepted);
            let directory = directory.lock().unwrap();
            let seen = directory.members.get(&proof.user_id).map(|member| member.1);
            let origin = directory.origins.get(&proof.user_id).cloned();
            assert_eq!(*directory.changes.borrow(), [0, 1, 1, 1, 2][round]);
            if accepted {
                assert!(seen.is_some());
                assert_eq!(origin.is_some(), round == 1);
            } else {
                assert_eq!(seen, previous_seen);
                assert_eq!(origin, previous_origin);
            }
            previous_seen = seen;
            previous_origin = origin;
        }
    }

    #[tokio::test]
    async fn encrypted_directory_keeps_valid_presence_when_optional_origin_expires() {
        let user = DeviceIdentity::generate();
        let office = DeviceIdentity::generate();
        let viewer = DeviceIdentity::generate();
        let now = unix_seconds_now();
        let consent = OriginConsent::new(&user, &office.public(), now - 1);
        let origin = RegistrationOrigin::new(&office, "Windows 10 office", consent).unwrap();
        let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
        let entries = vec![FederatedPresenceWithOrigin {
            presence: FederatedPresence {
                announce: proof.clone(),
                expires_at_secs: now + 10,
            },
            origin: Some(origin),
            origin_hops: None,
        }];
        let mut frame = RESPONSE_V6.to_vec();
        frame.push(1);
        frame.extend(bincode::serialize(&(entries, None::<GatewayRoute>)).unwrap());
        let (outgoing, incoming) = tokio::io::duplex(MAX_PLAINTEXT * 2);
        let office_public = office.public();
        let (client, server) = tokio::join!(
            crate::transport::SecureChannel::connect(outgoing, &viewer, Some(&office_public)),
            crate::transport::SecureChannel::accept(incoming, &office)
        );
        let mut client = client.unwrap();
        let mut server = server.unwrap();
        let (sent, bytes) = tokio::join!(server.send(&frame), client.recv());
        sent.unwrap();
        let mut response = DirectoryResponse::new(office_public);
        assert!(response.add_page(&bytes.unwrap()).is_some());
        assert!(response.expiries[&proof.user_id].origin.is_none());
    }

    #[test]
    fn changed_participant_key_replaces_ineligible_origin_even_with_shorter_expiry() {
        let office = DeviceIdentity::generate();
        let original = DeviceIdentity::generate();
        let (signing, _) = original.secret_bytes();
        let changed = DeviceIdentity::from_secret_bytes(signing, [7; 32]);
        let account = Account::generate();
        let now = Instant::now();
        let unix = unix_seconds_now();
        let old_proof = Announce::new_with_account(&original, &account, "Duncan", 47474);
        let new_proof = Announce::new_with_account(&changed, &account, "Duncan", 47474);
        let old_origin = RegistrationOrigin::new(
            &office,
            "Windows 10 office",
            OriginConsent::new(&original, &office.public(), unix + 14),
        )
        .unwrap();
        let new_origin = RegistrationOrigin::new(
            &office,
            "Windows 10 office",
            OriginConsent::new(&changed, &office.public(), unix + 10),
        )
        .unwrap();
        let mut target = BridgeDirectory::default();
        target
            .register(&original.public(), Some(&old_proof), true, now)
            .unwrap();
        target.import_with_origins(
            &[FederatedPresenceWithOrigin {
                presence: FederatedPresence {
                    announce: old_proof,
                    expires_at_secs: unix + 15,
                },
                origin: Some(old_origin),
                origin_hops: None,
            }],
            unix,
        );
        target
            .register(&changed.public(), Some(&new_proof), true, now)
            .unwrap();
        target.import_with_origins(
            &[FederatedPresenceWithOrigin {
                presence: FederatedPresence {
                    announce: new_proof,
                    expires_at_secs: unix + 15,
                },
                origin: Some(new_origin),
                origin_hops: None,
            }],
            unix,
        );
        assert!(
            target.export_with_origins(now, unix)[0]
                .origin
                .as_ref()
                .unwrap()
                .valid_for(&changed.public(), unix)
        );
    }

    #[test]
    fn foreign_origin_survives_local_registration_and_unsigned_omission() {
        let now = Instant::now();
        let unix = unix_seconds_now();
        let user = DeviceIdentity::generate();
        let office = DeviceIdentity::generate();
        let forwarder = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
        let mut source = BridgeDirectory::default();
        source.set_office_name("Windows 10 office");
        source
            .register(&user.public(), Some(&proof), true, now)
            .unwrap();
        source.apply_origin_request(
            &origin_request_at(&user, &office.public(), true, unix),
            &user.public(),
            Some(&office),
            unix,
        );
        let exported = source.export_with_origins(now, unix);
        let mut target = BridgeDirectory::default();
        target.set_office_name("Mac office");
        target
            .register(&user.public(), Some(&proof), true, now)
            .unwrap();
        target.apply_origin_request(
            &origin_request(&user, &forwarder.public(), false),
            &user.public(),
            Some(&forwarder),
            unix,
        );
        target.import_with_origins(&exported, unix);
        assert_eq!(
            target.export_with_origins(now, unix)[0]
                .origin
                .as_ref()
                .unwrap()
                .office_user_id(),
            office.user_id()
        );
        target
            .register(&user.public(), Some(&proof), true, now)
            .unwrap();
        target.apply_origin_request(
            &origin_request(&user, &forwarder.public(), false),
            &user.public(),
            Some(&forwarder),
            unix,
        );
        let omission = vec![FederatedPresenceWithOrigin {
            presence: exported[0].presence.clone(),
            origin: None,
            origin_hops: None,
        }];
        target.import_with_origins(&omission, unix);
        assert_eq!(
            target.export_with_origins(now, unix)[0]
                .origin
                .as_ref()
                .unwrap()
                .office_user_id(),
            office.user_id()
        );
    }

    #[test]
    fn origin_fixture_uses_one_clock_across_a_second_boundary() {
        let user = DeviceIdentity::generate();
        let office = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
        let mut directory = BridgeDirectory::default();
        directory.set_office_name("Fixture office");
        let now = Instant::now();
        directory
            .register(&user.public(), Some(&proof), true, now)
            .unwrap();
        // Crypto/request construction may cross a second after an earlier test
        // sample. A receiver cannot accept a lease outside its strict 15s bound.
        let before_construction = 100;
        let request_time = before_construction + 1;
        let request = origin_request_at(&user, &office.public(), true, request_time);
        assert!(!directory.apply_origin_request(
            &request,
            &user.public(),
            Some(&office),
            before_construction
        ));
        assert!(
            directory.export_with_origins(now, before_construction)[0]
                .origin
                .is_none()
        );
        assert!(directory.apply_origin_request(
            &request,
            &user.public(),
            Some(&office),
            request_time
        ));
        let exported = directory.export_with_origins(now, request_time);
        let origin = exported[0].origin.as_ref().unwrap();
        assert_eq!(origin.expires_at_secs(), request_time + ORIGIN_LEASE_SECS);
        assert!(origin.valid_for(&user.public(), request_time));
        assert!(!origin.valid_for(&user.public(), request_time + ORIGIN_LEASE_SECS));
    }

    #[test]
    fn origin_survives_forwarding_and_opt_out_removes_the_local_binding() {
        let now = Instant::now();
        let unix = unix_seconds_now();
        let user = DeviceIdentity::generate();
        let office = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
        let mut directory = BridgeDirectory::default();
        directory.set_office_name("Windows 10 office");
        let request = origin_request_at(&user, &office.public(), true, unix);
        directory
            .register(&user.public(), Some(&proof), true, now)
            .unwrap();
        assert!(directory.apply_origin_request(&request, &user.public(), Some(&office), unix));
        let exported = directory.export_with_origins(now, unix);
        let origin = exported[0].origin.as_ref().unwrap();
        assert_eq!(origin.office_name(), "Windows 10 office");
        assert!(origin.valid_for(&user.public(), unix));
        let deadline = origin.expires_at_secs();
        let mut forwarding = BridgeDirectory::default();
        forwarding.import_with_origins(&exported, unix);
        let mut next = BridgeDirectory::default();
        next.import_with_origins(&forwarding.export_with_origins(now, unix), unix);
        assert_eq!(
            next.export_with_origins(now, unix)[0]
                .origin
                .as_ref()
                .unwrap()
                .expires_at_secs(),
            deadline
        );
        directory
            .register(&user.public(), Some(&proof), true, now)
            .unwrap();
        assert!(directory.apply_origin_request(
            &origin_request(&user, &office.public(), false),
            &user.public(),
            Some(&office),
            unix
        ));
        assert!(directory.export_with_origins(now, unix)[0].origin.is_none());
        directory.import_with_origins(&exported, unix);
        assert!(
            directory.export_with_origins(now, unix)[0].origin.is_none(),
            "a federation loop cannot resurrect this office's withdrawn proof"
        );
        assert!(
            next.export_with_origins(now, deadline)
                .iter()
                .all(|entry| entry.origin.is_none())
        );
    }

    #[test]
    fn legacy_queries_cannot_receive_optional_origin_metadata() {
        let user = DeviceIdentity::generate();
        let office = DeviceIdentity::generate();
        let viewer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
        let viewer_proof =
            Announce::new_with_account(&viewer, &Account::generate(), "Viewer", 47475);
        let mut directory = BridgeDirectory::default();
        directory.set_office_name("Windows 10 office");
        directory
            .register(&user.public(), Some(&proof), true, Instant::now())
            .unwrap();
        directory.apply_origin_request(
            &origin_request(&user, &office.public(), true),
            &user.public(),
            Some(&office),
            unix_seconds_now(),
        );
        let peers = directory
            .register(&viewer.public(), Some(&viewer_proof), true, Instant::now())
            .unwrap();
        for request in [
            freshness_request().to_vec(),
            provenance_request().to_vec(),
            origin_request(&viewer, &office.public(), false),
        ] {
            let pages = directory.encode_snapshot(&request, &peers).unwrap();
            let mut response = DirectoryResponse::new(office.public());
            for page in pages {
                assert!(response.add_page(&page).is_some());
            }
            assert_eq!(
                response.expiries[&proof.user_id].origin.is_some(),
                request.starts_with(REQUEST_V6)
            );
            assert_eq!(
                response.expiries[&proof.user_id].origin_hops,
                if request == freshness_request() {
                    None
                } else {
                    Some(0)
                }
            );
            if request == provenance_request() {
                let pages = directory.encode_snapshot(&request, &peers).unwrap();
                let body = pages[0].strip_prefix(RESPONSE_V5).unwrap();
                let (entries, _): (Vec<FederatedPresenceSource>, Option<GatewayRoute>) =
                    bincode::deserialize(&body[1..]).unwrap();
                assert!(
                    entries
                        .iter()
                        .any(|entry| entry.presence.announce.user_id == proof.user_id
                            && entry.origin_hops == Some(0))
                );
            }
        }
    }

    #[test]
    fn provenance_pages_reject_invalid_distances_and_mixed_versions() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Stella", 1);
        let mut entry = FederatedPresenceSource {
            presence: FederatedPresence {
                announce: proof,
                expires_at_secs: unix_seconds_now() + 15,
            },
            origin_hops: Some(MAX_ORIGIN_HOPS + 1),
        };
        let frame = |entry: &FederatedPresenceSource, last| {
            let mut frame = Vec::from(RESPONSE_V5);
            frame.push(u8::from(last));
            frame.extend(
                bincode::serialize(&(vec![entry.clone()], Option::<GatewayRoute>::None)).unwrap(),
            );
            frame
        };
        let mut response = DirectoryResponse::new(device.public());
        assert!(response.add_page(&frame(&entry, true)).is_none());
        entry.origin_hops = Some(0);
        let mut response = DirectoryResponse::new(device.public());
        assert!(response.add_page(&frame(&entry, false)).is_some());
        let mut legacy = Vec::from(RESPONSE_V4);
        legacy.push(1);
        legacy.extend(
            bincode::serialize(&(vec![entry.presence], Option::<GatewayRoute>::None)).unwrap(),
        );
        assert!(response.add_page(&legacy).is_none());
    }

    #[test]
    fn versioned_directory_preserves_distance_and_legacy_is_unknown() {
        let account = Account::generate();
        let device = DeviceIdentity::generate();
        let querying = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &account, "Stella", 47475);
        let query = Announce::new_with_account(&querying, &account, "Query", 47475);
        let mut directory = BridgeDirectory::default();
        directory
            .register(&device.public(), Some(&proof), true, Instant::now())
            .unwrap();
        let proofs = directory
            .register(&querying.public(), Some(&query), true, Instant::now())
            .unwrap();
        for request in [provenance_request(), freshness_request()] {
            let mut response = DirectoryResponse::new(DeviceIdentity::generate().public());
            for page in directory.encode_snapshot(request, &proofs).unwrap() {
                response.add_page(&page).unwrap();
            }
            let metadata = response.expiries.get(&proof.user_id).unwrap();
            assert_eq!(
                metadata.origin_hops,
                if request == provenance_request() {
                    Some(0)
                } else {
                    None
                }
            );
        }
        let mut legacy = BridgeDirectory::default();
        legacy.import_federated(
            &directory.export_federated(Instant::now(), unix_seconds_now()),
            unix_seconds_now(),
        );
        assert!(
            legacy
                .export_presence_sources(Instant::now(), unix_seconds_now())
                .iter()
                .all(|p| p.origin_hops.is_none())
        );
    }

    #[test]
    fn origin_distance_survives_forwarding_without_extending_presence() {
        let account = crate::identity::account::Account::generate();
        let device = crate::identity::device::DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &account, "Stella", 47475);
        let now = Instant::now();
        let unix = unix_seconds_now();
        let mut origin = BridgeDirectory::default();
        origin
            .register(&device.public(), Some(&proof), true, now)
            .unwrap();
        let original = origin.export_presence_sources(now, unix);
        assert_eq!(original[0].origin_hops, Some(0));
        let mut middle = BridgeDirectory::default();
        middle.import_presence_sources(&original, unix);
        let forwarded = middle.export_presence_sources(now, unix);
        assert_eq!(forwarded[0].origin_hops, Some(1));
        assert_eq!(
            forwarded[0].presence.expires_at_secs,
            original[0].presence.expires_at_secs
        );
        let mut last = BridgeDirectory::default();
        last.import_presence_sources(&forwarded, unix);
        assert_eq!(
            last.export_presence_sources(now, unix)[0].origin_hops,
            Some(2)
        );
        last.import_presence_sources(&original, unix);
        assert_eq!(
            last.export_presence_sources(now, unix)[0].origin_hops,
            Some(1)
        );
        assert!(
            last.export_presence_sources(now + TTL, unix + TTL.as_secs())
                .is_empty()
        );
    }

    #[test]
    fn only_contiguous_imports_from_one_peer_can_skip_echo() {
        let mut directory = BridgeDirectory::default();
        let first = DeviceIdentity::generate().public();
        let second = DeviceIdentity::generate().public();
        let member = DeviceIdentity::generate();
        let local = DeviceIdentity::generate();
        let account = Account::generate();
        let now = unix_seconds_now();
        let mut entry = FederatedPresence {
            announce: Announce::new_with_account(&member, &account, "member", 47475),
            expires_at_secs: now + 10,
        };
        for peer in [&first, &first, &second] {
            directory.import_from(peer, |d| {
                d.import_federated(std::slice::from_ref(&entry), now)
            });
            entry.expires_at_secs += 1;
            if peer == &first {
                assert_eq!(
                    directory.sole_import_source(0, *directory.changes.borrow()),
                    Some(first.clone())
                );
            }
        }
        assert_eq!(directory.sole_import_source(0, 3), None);
        assert_eq!(directory.sole_import_source(2, 3), Some(second.clone()));
        let announcement = Announce::new_with_account(&local, &account, "local", 47476);
        directory
            .register(&local.public(), Some(&announcement), true, Instant::now())
            .unwrap();
        directory.import_from(&second, |d| {
            d.import_federated(std::slice::from_ref(&entry), now)
        });
        assert_eq!(*directory.changes.borrow(), 5);
        assert_eq!(
            directory.sole_import_source(3, 5),
            None,
            "a coalesced local registration must reach both relays"
        );
        assert_eq!(directory.sole_import_source(4, 5), Some(second));
    }

    #[test]
    fn federated_duplicate_presence_is_quiet_but_newer_origin_wakes_subscribers() {
        let mut directory = BridgeDirectory::default();
        let mut first = directory.subscribe_changes();
        let second = directory.subscribe_changes();
        let now = unix_seconds_now();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "member",
            47475,
        );
        let mut entry = FederatedPresence {
            announce: proof,
            expires_at_secs: now + 10,
        };
        directory.import_federated(&[entry.clone()], now);
        assert!(first.has_changed().unwrap());
        assert!(second.has_changed().unwrap());
        first.borrow_and_update();
        directory.import_federated(&[entry.clone()], now);
        assert!(
            !first.has_changed().unwrap(),
            "equal forwarded leases must not cause federation wake loops"
        );
        entry.expires_at_secs += 1;
        directory.import_federated(&[entry], now);
        assert!(first.has_changed().unwrap());
    }

    #[test]
    fn directory_freshness_rejects_expired_and_out_of_budget_origin_lifetimes() {
        let now = unix_seconds_now();
        let entries: Vec<_> = [now.saturating_sub(1), now, now + 90, now + 7]
            .into_iter()
            .map(|expiry| FederatedPresence {
                announce: Announce::new_with_account(
                    &DeviceIdentity::generate(),
                    &Account::generate(),
                    "Peer",
                    1,
                ),
                expires_at_secs: expiry,
            })
            .collect();
        let valid_id = entries[3].announce.user_id.clone();
        let mut frame = Vec::from(RESPONSE_V4);
        frame.push(1);
        frame.extend_from_slice(
            &bincode::serialize(&(entries, Option::<GatewayRoute>::None)).unwrap(),
        );
        let mut response = DirectoryResponse::new(DeviceIdentity::generate().public());
        assert!(matches!(
            response.add_page(&frame),
            Some(DirectoryProgress::Complete(_))
        ));
        assert_eq!(
            response.expiries.len(),
            1,
            "unusable freshness may supply hints but never online evidence"
        );
        assert!(response.expiries.contains_key(&valid_id));
        assert!(
            response.expiries[&valid_id]
                .expires_at
                .saturating_duration_since(Instant::now())
                <= Duration::from_secs(7)
        );
    }

    #[test]
    fn directory_response_cannot_mix_freshness_and_legacy_pages() {
        let mut frame = Vec::from(RESPONSE_V4);
        frame.push(0);
        frame.extend_from_slice(
            &bincode::serialize(&(
                Vec::<FederatedPresence>::new(),
                Option::<GatewayRoute>::None,
            ))
            .unwrap(),
        );
        let mut response = DirectoryResponse::new(DeviceIdentity::generate().public());
        assert!(matches!(
            response.add_page(&frame),
            Some(DirectoryProgress::More)
        ));
        let legacy = encode_response(&[]).unwrap();
        assert!(response.add_page(&legacy[0]).is_none());
    }

    #[test]
    fn logged_out_directory_member_expires_within_twenty_seconds_across_federation() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Messi10", 1);
        let observed = Instant::now();
        let unix_now = unix_seconds_now();
        let mut origin = BridgeDirectory::default();
        origin
            .register(&device.public(), Some(&proof), true, observed)
            .unwrap();
        assert!(origin.has_live_presence(observed, unix_now));
        assert!(!origin.has_live_presence(observed + TTL, unix_now + TTL.as_secs()));
        let exported = origin.export_federated(observed, unix_now);
        assert_eq!(exported[0].expires_at_secs, unix_now + 15);
        let mut relay = BridgeDirectory::default();
        relay.import_federated(&exported, unix_now);
        assert!(relay.has_live_presence(observed, unix_now));
        assert!(!relay.has_live_presence(observed + TTL, unix_now + TTL.as_secs()));
        let forwarded = relay.export_federated(observed + Duration::from_secs(10), unix_now + 10);
        assert_eq!(forwarded[0].expires_at_secs, unix_now + 15);
        relay.import_federated(&forwarded, unix_now + 14);
        assert!(
            relay
                .export_federated(observed + Duration::from_secs(20), unix_now + 20)
                .is_empty()
        );
        assert!(
            origin
                .export_federated(observed + Duration::from_secs(20), unix_now + 20)
                .is_empty()
        );
    }

    #[test]
    fn deployed_forty_five_second_directory_proof_still_decodes_and_forwards() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Legacy", 1);
        let now = unix_seconds_now();
        let origin = now + 45;
        let mut directory = BridgeDirectory::default();
        directory.import_federated(
            &[FederatedPresence {
                announce: proof.clone(),
                expires_at_secs: origin,
            }],
            now,
        );
        assert_eq!(
            directory.export_federated(Instant::now(), now)[0].expires_at_secs,
            origin
        );
        let pages = directory
            .encode_snapshot(freshness_request(), &[proof])
            .unwrap();
        let mut response = DirectoryResponse::new(DeviceIdentity::generate().public());
        for page in pages {
            assert!(response.add_page(&page).is_some());
        }
        assert_eq!(response.expiries.len(), 1);
    }

    #[test]
    fn freshness_response_preserves_forwarded_origin_deadline() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "remote", 1);
        let now = unix_seconds_now();
        let deadline = now + 3;
        let mut directory = BridgeDirectory::default();
        directory.import_federated(
            &[FederatedPresence {
                announce: proof.clone(),
                expires_at_secs: deadline,
            }],
            now,
        );
        for _ in 0..2 {
            let pages = directory
                .encode_snapshot(freshness_request(), std::slice::from_ref(&proof))
                .unwrap();
            let mut response = DirectoryResponse::new(DeviceIdentity::generate().public());
            for page in pages {
                assert!(response.add_page(&page).is_some());
            }
            assert!(
                response.expiries[&proof.user_id]
                    .expires_at
                    .saturating_duration_since(Instant::now())
                    <= Duration::from_secs(3)
            );
            assert_eq!(
                directory.export_federated(Instant::now(), now)[0].expires_at_secs,
                deadline
            );
        }
        let pages = directory
            .encode_snapshot(request(), std::slice::from_ref(&proof))
            .unwrap();
        let mut legacy = DirectoryResponse::new(DeviceIdentity::generate().public());
        for page in pages {
            assert!(legacy.add_page(&page).is_some());
        }
        assert!(
            legacy.expiries.is_empty(),
            "legacy introductions cannot prove origin freshness"
        );
        directory.import_federated(&[], deadline);
        assert!(
            directory
                .export_federated(Instant::now(), deadline)
                .is_empty()
        );
    }

    #[test]
    fn legacy_directory_snapshots_keep_their_original_bound() {
        let account = Account::generate();
        let proofs: Vec<_> = (0..140)
            .map(|_| {
                Announce::new_with_account(&DeviceIdentity::generate(), &account, "member", 47475)
            })
            .collect();
        let relay = DeviceIdentity::generate();
        for request in [legacy_request(), gateway_request()] {
            let mut response = DirectoryResponse::new(relay.public());
            let mut count = None;
            for page in encode_for_request(request, &proofs, None).unwrap() {
                if let DirectoryProgress::Complete((members, _)) = response.add_page(&page).unwrap()
                {
                    count = Some(members.len());
                }
            }
            assert_eq!(count, Some(LEGACY_MAX_MEMBERS));
        }
    }

    #[test]
    fn modern_directory_registers_and_returns_more_than_128_members() {
        let account = Account::generate();
        let mut directory = BridgeDirectory::default();
        let now = Instant::now();
        let identities: Vec<_> = (0..130).map(|_| DeviceIdentity::generate()).collect();
        let mut snapshot = Vec::new();
        for identity in &identities {
            let proof = Announce::new_with_account(identity, &account, "member", 47475);
            snapshot = directory
                .register(&identity.public(), Some(&proof), true, now)
                .expect("a modern directory must not reject its 129th member");
        }
        assert_eq!(snapshot.len(), 129);
        let relay = DeviceIdentity::generate();
        let mut response = DirectoryResponse::new(relay.public());
        let mut complete = false;
        for page in encode_response_with_gateway(&snapshot, None).unwrap() {
            match response
                .add_page(&page)
                .expect("modern snapshot must decode beyond 128 entries")
            {
                DirectoryProgress::More => {}
                DirectoryProgress::Complete((members, _)) => {
                    assert_eq!(members.len(), 129);
                    complete = true;
                }
            }
        }
        assert!(complete);
    }

    #[test]
    fn scalable_request_is_explicitly_versioned() {
        assert!(is_request(b"MTBD3Q"));
        assert_eq!(request(), b"MTBD3Q");
    }

    #[test]
    fn response_assembly_rejects_conflicting_gateway_routes_across_pages() {
        let relay = DeviceIdentity::generate();
        let first_gateway = DeviceIdentity::generate();
        let second_gateway = DeviceIdentity::generate();
        let account = Account::generate();
        let first_proof =
            Announce::new_post_office_with_account(&first_gateway, &account, "first", 47475);
        let second_proof =
            Announce::new_post_office_with_account(&second_gateway, &account, "second", 47476);
        let first_route = (first_gateway.user_id(), 50001);
        let second_route = (second_gateway.user_id(), 50002);
        let first_page = frame_v2(&[first_proof], Some(&first_route), false).unwrap();
        let second_page = frame_v2(&[second_proof], Some(&second_route), true).unwrap();
        let mut response = DirectoryResponse::new(relay.public());

        assert!(matches!(
            response.add_page(&first_page),
            Some(DirectoryProgress::More)
        ));
        assert!(response.add_page(&second_page).is_none());
    }

    #[test]
    fn directory_requests_distinguish_legacy_and_gateway_aware_clients() {
        assert!(is_request(b"MTBD1Q"));
        assert!(is_request(b"MTBD2Q"));
        assert_eq!(legacy_request(), b"MTBD1Q");
        assert_eq!(gateway_request(), b"MTBD2Q");
    }

    #[test]
    fn only_authenticated_visible_self_presence_can_join() {
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&a, &account, "A", 47475);
        let now = Instant::now();
        let mut directory = BridgeDirectory::default();
        assert!(
            directory
                .register(&b.public(), Some(&proof), true, now)
                .is_none()
        );
        assert!(
            directory
                .register(&a.public(), Some(&proof), false, now)
                .is_none()
        );
        assert_eq!(
            directory.register(&a.public(), Some(&proof), true, now),
            Some(Vec::new())
        );
        assert_eq!(
            directory
                .register(
                    &b.public(),
                    Some(&Announce::new_with_account(&b, &account, "B", 47476)),
                    true,
                    now
                )
                .unwrap(),
            vec![proof.clone()]
        );
        assert!(
            directory
                .register(&b.public(), None, true, now + TTL)
                .is_none()
        );
        assert!(directory.members.is_empty());
    }

    #[test]
    fn federated_presence_expires_and_excludes_relay_identities() {
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let relay = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&alice, &account, "Alice", 47475);
        let relay_proof = Announce::new_post_office_with_account(&relay, &account, "Relay", 47476);
        let now = Instant::now();
        let unix_now = unix_seconds_now();
        let mut origin = BridgeDirectory::default();
        origin
            .register(&alice.public(), Some(&proof), true, now)
            .unwrap();
        let mut remote = BridgeDirectory::default();
        let snapshot = origin.export_federated(now, unix_now);
        assert_eq!(snapshot.len(), 1);
        remote.import_federated(&snapshot, unix_now);
        remote.import_federated(
            &[FederatedPresence {
                announce: relay_proof,
                expires_at_secs: unix_now + TTL.as_secs(),
            }],
            unix_now,
        );
        let bob_proof = Announce::new_with_account(&bob, &account, "Bob", 47477);
        let visible = remote
            .register(&bob.public(), Some(&bob_proof), true, now)
            .unwrap();
        assert_eq!(visible, vec![proof.clone()]);
        assert!(
            remote
                .export_federated(now, unix_now + 46)
                .iter()
                .all(|entry| entry.announce.user_id != proof.user_id)
        );
    }

    #[test]
    fn post_office_cannot_register_as_a_directory_member() {
        let account = Account::generate();
        let relay = DeviceIdentity::generate();
        let proof = Announce::new_post_office_with_account(&relay, &account, "Relay", 47475);
        assert!(
            BridgeDirectory::default()
                .register(&relay.public(), Some(&proof), true, Instant::now())
                .is_none()
        );
    }

    #[test]
    fn federation_export_keeps_local_members_when_remote_capacity_is_full() {
        let now = Instant::now();
        let unix_now = unix_seconds_now();
        let account = Account::generate();
        let mut directory = BridgeDirectory::default();
        for index in 0..MAX_MEMBERS {
            let identity = DeviceIdentity::generate();
            let announce =
                Announce::new_with_account(&identity, &account, format!("Remote {index}"), 47475);
            directory.remote_members.insert(
                announce.user_id.clone(),
                FederatedPresence {
                    announce,
                    expires_at_secs: unix_now + TTL.as_secs(),
                },
            );
        }
        let local = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&local, &account, "Local", 47476);
        directory
            .register(&local.public(), Some(&proof), true, now)
            .unwrap();
        let exported = directory.export_federated(now, unix_now);
        assert_eq!(exported.len(), MAX_MEMBERS);
        assert!(
            exported
                .iter()
                .any(|entry| entry.announce.user_id == proof.user_id)
        );
    }

    #[test]
    fn response_rejects_tampered_or_trailing_proofs() {
        let a = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&a, &Account::generate(), "A", 47475);
        let encoded = encode_response(std::slice::from_ref(&proof)).unwrap();
        assert_eq!(encoded.len(), 1);
        assert_eq!(decode_response(&encoded[0]), Some((vec![proof], true)));
        let mut trailing = encoded[0].clone();
        trailing.push(0);
        assert!(decode_response(&trailing).is_none());
    }

    #[test]
    fn encoder_omits_proofs_that_the_decoder_cannot_accept() {
        let identity = DeviceIdentity::generate();
        let unbound = Announce::new(&identity, "unbound", 47475);
        let encoded = encode_response(std::slice::from_ref(&unbound)).unwrap();
        assert_eq!(decode_response(&encoded[0]), Some((vec![], true)));
        let hub = Announce::new_post_office(&identity, "unbound hub", 47475);
        assert!(encode_response_with_gateway(&[hub], Some((identity.user_id(), 50000))).is_none());
    }

    #[test]
    fn version_two_response_binds_gateway_port_to_a_signed_post_office_proof() {
        let identity = DeviceIdentity::generate();
        let proof =
            Announce::new_post_office_with_account(&identity, &Account::generate(), "hub", 47475);
        let route = (identity.user_id(), 50000);
        let pages = encode_response_with_gateway(std::slice::from_ref(&proof), Some(route.clone()))
            .unwrap();
        assert_eq!(
            decode_response_with_gateway(&pages[0]),
            Some((vec![proof.clone()], Some(route), true))
        );
        assert!(encode_response_with_gateway(&[proof], Some(("a".repeat(32), 50000))).is_none());
    }

    #[test]
    fn paged_response_places_gateway_port_with_its_signed_proof() {
        let account = Account::generate();
        let mut proofs: Vec<_> = (0..80)
            .map(|_| {
                Announce::new_with_account(
                    &DeviceIdentity::generate(),
                    &account,
                    "long name".repeat(100),
                    47475,
                )
            })
            .collect();
        let hub = DeviceIdentity::generate();
        let route = (hub.user_id(), 50000);
        proofs.push(Announce::new_post_office_with_account(
            &hub, &account, "hub", 47476,
        ));
        let pages = encode_response_with_gateway(&proofs, Some(route.clone())).unwrap();
        assert!(pages.len() > 1);
        let mut found = Vec::new();
        let mut previous_entries: Vec<Announce> = Vec::new();
        for page in pages {
            let (entries, gateway, last) = decode_response_with_gateway(&page).unwrap();
            assert_eq!(page, frame_v2(&entries, gateway.as_ref(), last).unwrap());
            if let Some(first) = entries.first()
                && !previous_entries.is_empty()
            {
                previous_entries.push(first.clone());
                let previous_route = previous_entries
                    .iter()
                    .any(|p| p.user_id == route.0)
                    .then_some(&route);
                assert!(frame_v2(&previous_entries, previous_route, false).is_none());
            }
            previous_entries = entries.clone();
            if let Some(gateway) = gateway {
                assert_eq!(gateway, route);
                assert!(entries.iter().any(|entry| entry.user_id == hub.user_id()));
                found.push(gateway);
            }
        }
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn gateway_proof_is_shared_only_after_visible_self_registration() {
        let a = DeviceIdentity::generate();
        let e = DeviceIdentity::generate();
        let account = Account::generate();
        let a_proof = Announce::new_with_account(&a, &account, "A", 47475);
        let remote = Announce::new_post_office_with_account(&e, &account, "E", 47476);
        let gateway = Arc::new(Mutex::new(Some(GatewayProof {
            announce: remote.clone(),
            proxy_port: 50000,
        })));
        let mut directory = BridgeDirectory::with_gateway(Arc::clone(&gateway));
        let now = Instant::now();

        assert!(directory.register(&a.public(), None, true, now).is_none());
        assert!(
            directory
                .register(&a.public(), Some(&a_proof), false, now)
                .is_none()
        );
        assert_eq!(
            directory.register(&a.public(), Some(&a_proof), true, now),
            Some(vec![remote])
        );
        *gateway.lock().unwrap() = None;
        assert_eq!(
            directory.register(&a.public(), Some(&a_proof), true, now),
            Some(Vec::new())
        );
    }

    #[test]
    fn a_full_directory_is_paged_without_losing_identities() {
        let account = Account::generate();
        let proofs: Vec<_> = (0..MAX_MEMBERS)
            .map(|_| {
                Announce::new_with_account(
                    &DeviceIdentity::generate(),
                    &account,
                    "long name".repeat(100),
                    47475,
                )
            })
            .collect();
        let mut encoded_entries = 0;
        let pages = encode_pages(&proofs, RESPONSE, None, |bytes, proof| {
            encoded_entries += 1;
            bincode::serialize_into(bytes, proof)
        })
        .unwrap();
        assert_eq!(encoded_entries, MAX_MEMBERS);
        assert!(pages.len() > 1);
        let mut decoded = Vec::new();
        for (i, page) in pages.iter().enumerate() {
            let (members, last) = decode_response(page).unwrap();
            assert_eq!(last, i == pages.len() - 1);
            decoded.extend(members);
        }
        decoded.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        let mut expected = proofs;
        expected.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        assert_eq!(decoded, expected);
    }
}
