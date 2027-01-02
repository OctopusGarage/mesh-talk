//! A browser proves possession of its enrolled signing key for each lookup.
//! Outstanding challenges belong to the lifetime of this gateway listener.
mod account;
mod availability;
mod lan;
pub(super) use account::OfficeHint;
pub use lan::LanOfficeDirectory;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GatewayOffer {
    pub origin: String,
    pub root: Option<String>,
    pub offices: Vec<OfficeHint>,
}

impl GatewayOffer {
    pub(super) fn valid(&self) -> bool {
        let Ok(url) = crate::browser_gateway::https_origin(&self.origin) else {
            return false;
        };
        self.origin.len() <= 255
            && url.origin().ascii_serialization() == self.origin
            && account::valid_root(&url, self.root.as_deref()).is_some()
            && serde_json::to_string(&self.offices)
                .ok()
                .and_then(|s| account::office_hints(&s))
                .is_some()
    }
}

const CONFIGURED_OFFICE_LIMIT: usize = 8;
const LAN_OFFICE_LIMIT: usize = 8;

pub(super) fn merge_offices(
    target: &mut Vec<OfficeHint>,
    additions: impl IntoIterator<Item = OfficeHint>,
) {
    merge_unique(target, additions, CONFIGURED_OFFICE_LIMIT);
}

fn append_lan_offices(target: &mut Vec<OfficeHint>, discovered: lan::Batch, node: &Node) {
    merge_unique(
        target,
        discovered.current(node),
        CONFIGURED_OFFICE_LIMIT + LAN_OFFICE_LIMIT,
    );
}

fn merge_unique(
    target: &mut Vec<OfficeHint>,
    additions: impl IntoIterator<Item = OfficeHint>,
    limit: usize,
) {
    for hint in additions {
        if target.len() >= limit {
            break;
        }
        if !target
            .iter()
            .any(|old| old.key == hint.key || old.url == hint.url)
        {
            target.push(hint);
        }
    }
}

use super::Node;
use crate::discovery::Announce;
use crate::identity::device::{DeviceIdentity, PublicIdentity};
use rand_core::{OsRng, RngCore};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CONTACT_PAGE_SIZE: usize = 64;

// Sporadic matches in a sparse directory must not repeatedly shrink a
// full lookup batch to the few rows still needed for this page.
fn contact_refill_width(width: usize, accepted: usize, remaining: usize) -> usize {
    if accepted * 2 < width {
        (width * 2).min(super::queries::CONTACT_HISTORY_BATCH)
    } else {
        remaining
    }
}

struct DirectoryDevice {
    account: String,
    public: PublicIdentity,
    // Only the current roster provides a last-seen time. Historical devices
    // require independent account history before they can supply a row.
    seen: Option<Instant>,
}

type VerifiedPhoneGrant = ([u8; 32], PublicIdentity);

pub struct BrowserAccess {
    pub(crate) remarks: Option<Arc<dyn crate::browser_gateway::PhoneRemarks>>,
    pub(crate) exclusions: Option<crate::browser_gateway::PhoneExclusions>,
    offices: Vec<OfficeHint>,
    lan: lan::Discovery,
    directory_offices: Mutex<(Vec<OfficeHint>, lan::Batch)>,
    grants: Arc<tokio::sync::RwLock<()>>,
    verified: Mutex<HashMap<String, VerifiedPhoneGrant>>,
    // Drop the directory profile reference before the node can close it.
    directory_history: super::transcript_repository::PhoneHistory,
    node: Arc<Node>,
    last_warning: Mutex<Option<Instant>>,
    challenges: Mutex<HashMap<[u8; 32], Instant>>,
    // One short window per granted phone, no plaintext or persistent offsets.
    history_windows: Mutex<HashMap<String, account::HistoryWindow>>,
}

impl BrowserAccess {
    pub fn open(node: Arc<Node>, gateway: &str) -> Result<Self, super::NodeError> {
        let access = Self::prepare(node);
        access.publish(gateway, None)?;
        Ok(access)
    }

    pub(crate) fn publish(
        &self,
        gateway: &str,
        root: Option<&[u8]>,
    ) -> Result<(), super::NodeError> {
        self.node.publish_phone_gateway(&GatewayOffer {
            origin: gateway.to_owned(),
            root: root.map(lan::encode_root),
            offices: self.offices.clone(),
        })
    }

    pub(crate) fn prepare(node: Arc<Node>) -> Self {
        // A host advertises only public endpoints. No office credentials
        // or automatic consent are shared between accounts on this machine.
        let configured = std::env::var("MESH_TALK_PWA_OFFICES")
            .ok()
            .and_then(|value| account::office_hints(&value))
            .unwrap_or_default();
        let mut offices = Vec::new();
        merge_offices(&mut offices, configured);
        merge_offices(
            &mut offices,
            node.public_office_origins()
                .filter(|(url, _)| url.len() <= 255)
                .map(|(url, key)| OfficeHint {
                    url: url.to_owned(),
                    key,
                    root: None,
                }),
        );
        Self {
            remarks: None,
            exclusions: None,
            lan: Default::default(),
            directory_offices: Mutex::new((offices.clone(), Default::default())),
            offices,
            directory_history: super::transcript_repository::PhoneHistory::new(
                node.storage.clone(),
            ),
            node,
            grants: Arc::default(),
            verified: Mutex::default(),
            last_warning: Mutex::default(),
            challenges: Mutex::default(),
            history_windows: Mutex::default(),
        }
    }
    pub async fn enroll(
        &self,
        device: PublicIdentity,
        signature: [u8; 64],
    ) -> Result<crate::identity::account::DeviceCertificate, super::NodeError> {
        let _guard = self.grants.write().await;
        let certificate = self
            .node
            .approve_browser_device(device.clone(), signature)
            .await?;
        self.node.grant_phone(&device)?;
        Ok(certificate)
    }
    pub async fn revoke(&self, fingerprint: &str) -> Result<bool, super::NodeError> {
        self.revoke_if(fingerprint, |commit| commit()).await
    }

    pub fn paired_phones(&self) -> Vec<String> {
        self.node
            .account_documents
            .lock()
            .expect("documents mutex")
            .granted_phone_ids()
    }

    pub async fn revoke_if<E: From<super::NodeError>>(
        &self,
        fingerprint: &str,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<bool, super::NodeError>) -> Result<bool, E>,
    ) -> Result<bool, E> {
        let _guard = self.grants.write().await;
        authorize(&mut || self.commit_revocation(fingerprint))
    }

    /// Wait outside the blocking pool. The returned operation holds exclusive
    /// grant access until the host commits or drops it after rechecking authority.
    pub async fn prepare_revocation(
        self: &Arc<Self>,
        fingerprint: String,
    ) -> impl FnOnce() -> Result<bool, super::NodeError> + Send + use<> {
        let guard = self.grants.clone().write_owned().await;
        let access = self.clone();
        move || {
            let _guard = guard;
            access.commit_revocation(&fingerprint)
        }
    }

    fn commit_revocation(&self, fingerprint: &str) -> Result<bool, super::NodeError> {
        if !self.node.revoke_phone(fingerprint)? {
            return Ok(false);
        }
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

    pub(crate) fn phone_directory_stamp(&self) -> u64 {
        self.node
            .roster
            .lock()
            .expect("roster")
            .phone_directory_stamp(Instant::now())
    }

    /// A freshness hint can only renew an already verified projection from
    /// this exact subscription. No contact identifiers leave the gateway.
    pub(crate) fn phone_freshness(&self, nonce: &[u8; 32]) -> String {
        let expires = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            + 10;
        let proof = format!(
            "mesh-talk-phone-fresh-v1\n{}\n{expires}",
            hex::encode(nonce)
        );
        let signature = self.node.identity.sign(proof.as_bytes());
        format!("fresh/{expires}/{}", hex::encode(signature))
    }

    pub(crate) async fn phone_authorized(
        &self,
        device: &PublicIdentity,
    ) -> Result<(), super::NodeError> {
        let _grant = self.granted(device).await?;
        Ok(())
    }
    async fn granted(
        &self,
        device: &PublicIdentity,
    ) -> Result<tokio::sync::RwLockReadGuard<'_, ()>, super::NodeError> {
        let grants = self.grants.read().await;
        self.require_certified(device)?;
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
        let denied = || super::NodeError::Authorization("browser access revoked".into());
        let hash = self.node.phone_grant_hash(device).ok_or_else(denied)?;
        let id = device.user_id();
        if self
            .verified
            .lock()
            .expect("phone proofs")
            .get(&id)
            .is_some_and(|(known, public)| *known == hash && public == device)
        {
            return Ok(());
        }
        if !self.node.phone_grant_matches(device, hash)
            || self.node.phone_grant_hash(device) != Some(hash)
        {
            return Err(denied());
        }
        let mut proofs = self.verified.lock().expect("phone proofs");
        if proofs.len() >= 64 {
            proofs.clear();
        }
        proofs.insert(id, (hash, device.clone()));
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

    // The caller holds the current grant and privacy gate, never the roster
    // mutex. Recheck proofs and contact eligibility on each signed page.
    fn directory_proofs(
        &self,
        devices: &[DirectoryDevice],
    ) -> Result<Vec<Announce>, super::NodeError> {
        self.directory_history
            .checked_page(|page| self.select_directory_proofs(devices, page))
    }

    // Keep the pass local and side-effect free. A changed transcript source
    // may require a second pass before we can expose any part of this page.
    fn select_directory_proofs(
        &self,
        devices: &[DirectoryDevice],
        history_page: &super::transcript_repository::PhoneHistoryPage<'_>,
    ) -> Result<Vec<Announce>, super::NodeError> {
        let mut groups = devices.chunk_by(|a, b| a.account == b.account);
        let resolve = |group: &[DirectoryDevice], roster: bool| {
            group
                .iter()
                .filter(|d| d.seen.is_some() == roster)
                .find_map(|d| {
                    let proof = self.recipient_proof(&d.public.user_id())?;
                    (proof.tcp_port != 0
                        && proof.public() == d.public
                        && proof.account_id().as_ref() == Some(&d.account))
                    .then_some(proof)
                })
        };
        let restored = std::cell::LazyCell::new(|| {
            self.node
                .recovery_contacts
                .iter()
                .map(String::as_str)
                .collect::<std::collections::HashSet<_>>()
        });
        let mut history = self.node.contact_history_lookup();
        history.phone = Some(history_page);
        let mut page = Vec::new();
        let target = CONTACT_PAGE_SIZE + 1;
        let mut width = target;
        while page.len() < target {
            // Start with just the page and its continuation. Never split an
            // account or repeat a successful roster proof during fallback.
            let mut checked = Vec::new();
            let mut candidates = Vec::new();
            let mut confirmed = page.len();
            for group in groups.by_ref().take(width) {
                let proof = resolve(group, true);
                let account = &group[0].account;
                if proof.is_some() {
                    confirmed += 1;
                } else if group.iter().any(|d| d.seen.is_none())
                    && !restored.contains(account.as_str())
                {
                    candidates.push(account.clone());
                }
                checked.push((group, proof));
                if confirmed == target {
                    break;
                }
            }
            if checked.is_empty() {
                break;
            }
            let previous = history.matching_accounts(&candidates)?;
            let before = page.len();
            for (group, proof) in checked {
                let account = &group[0].account;
                if let Some(proof) = proof {
                    page.push(proof);
                } else if (restored.contains(account.as_str()) || previous.contains(account))
                    && let Some(proof) = resolve(group, false)
                {
                    page.push(proof);
                }
                if page.len() == target {
                    break;
                }
            }
            width = contact_refill_width(width, page.len() - before, target - page.len());
        }
        Ok(page)
    }

    /// Recipient rows exclude peer addresses. Only verified account siblings
    /// can appear in the separately signed gateway list.
    pub async fn contacts(
        &self,
        device: &PublicIdentity,
        nonce: [u8; 32],
        signature: [u8; 64],
        avatars: &std::collections::HashMap<String, String>,
    ) -> Result<serde_json::Value, super::NodeError> {
        self.contacts_page(device, nonce, signature, avatars, None)
            .await
    }

    pub async fn contacts_page(
        &self,
        device: &PublicIdentity,
        nonce: [u8; 32],
        signature: [u8; 64],
        avatars: &std::collections::HashMap<String, String>,
        after: Option<&str>,
    ) -> Result<serde_json::Value, super::NodeError> {
        self.contacts_page_options(device, nonce, signature, avatars, after, false)
            .await
    }

    pub(crate) async fn contacts_page_options(
        &self,
        device: &PublicIdentity,
        nonce: [u8; 32],
        signature: [u8; 64],
        avatars: &std::collections::HashMap<String, String>,
        after: Option<&str>,
        availability: bool,
    ) -> Result<serde_json::Value, super::NodeError> {
        self.authenticate(
            device,
            nonce,
            if availability {
                b"mesh-talk-browser-availability-v1"
            } else {
                b"mesh-talk-browser-contacts-v1"
            },
            after.unwrap_or_default().as_bytes(),
            signature,
        )?;
        // Never hold phone authorization or a privacy guard over a network wait.
        drop(self.granted(device).await?);
        let discovered = self
            .lan
            .lookup(&self.node, &self.offices, LAN_OFFICE_LIMIT)
            .await;
        // Host policy can read disk. Do not hold grants, privacy or the
        // roster while waiting. A failed read must not reveal hidden rows.
        let (excluded, remarks) = if let Some(read) = self.exclusions.clone() {
            let store = self.remarks.clone();
            let unavailable =
                || super::NodeError::Authorization("phone directory unavailable".into());
            let node = self.node.clone();
            node.runtime_work
                .admit()
                .ok_or_else(unavailable)?
                .spawn_blocking(move || {
                    let excluded = read(&node)?;
                    // A locked or unavailable host withholds remarks. A missing
                    // projection is different from an explicit removal.
                    let remarks = store.and_then(|s| s.snapshot().ok());
                    Ok::<_, String>((excluded, remarks))
                })
                .await
                .map_err(|_| unavailable())?
                .into_inner()
                .map_err(|_| unavailable())?
        } else {
            Default::default()
        };
        let _grant = self.granted(device).await?;
        let _transition = self.node.privacy.gate.read().await;
        self.require_certified(device)?;
        let own = self.node.account_id();
        let now = Instant::now();
        let eligible = |id: &str| {
            id != own && after.is_none_or(|cursor| id > cursor) && !excluded.contains(id)
        };
        let mut online = std::collections::HashSet::new();
        let mut peers: Vec<_> = self
            .node
            .roster
            .lock()
            .expect("roster")
            .peer_records()
            .filter(|p| !p.post_office)
            .filter_map(|p| {
                let account = p.account_id.as_ref()?;
                if !eligible(account) {
                    return None;
                }
                if p.presence_deadline(now).is_some() {
                    online.insert(p.account_id.clone());
                }
                Some(DirectoryDevice {
                    account: account.clone(),
                    public: p.public.clone(),
                    seen: Some(p.last_seen),
                })
            })
            .collect();
        peers.sort_unstable_by_key(|p| std::cmp::Reverse(p.seen));
        let mut offline: Vec<_> = self
            .node
            .historical_dm_peers()
            .into_iter()
            .filter_map(|proof| {
                let account = proof.account_id().filter(|id| eligible(id))?;
                Some(DirectoryDevice {
                    account,
                    public: proof.public(),
                    seen: None,
                })
            })
            .collect();
        offline.sort_unstable_by_key(|p| p.public.ed25519_pub);
        peers.extend(offline);
        // Stable account order preserves roster priority and device fallback.
        peers.sort_by(|a, b| a.account.cmp(&b.account));
        let mut proofs = self.directory_proofs(&peers)?;
        drop(peers);
        let mut remaining = 256 * 1024;
        let next = if proofs.len() > CONTACT_PAGE_SIZE {
            proofs.pop();
            proofs.last().and_then(|p| p.account_id())
        } else {
            None
        };
        let note_links = if availability && after.is_none() && remarks.is_some() {
            self.note_links(device, nonce)
        } else {
            None
        };
        let availability = if availability {
            self.availability_grants(device, &proofs, nonce)
        } else {
            None
        };
        // Seal private remarks only for this phone, in verified page order.
        // Never mix them into public peer announcements, office hints or logs.
        let sealed_remarks = if let Some(remarks) = remarks {
            let names: Vec<_> = proofs
                .iter()
                .map(|p| {
                    p.account_id()
                        .and_then(|id| remarks.get(&id))
                        .filter(|alias| alias.len() <= 1024 && alias.chars().count() <= 256)
                })
                .collect();
            let body = serde_json::json!([
                "mesh-talk-phone-remarks-v1",
                hex::encode(nonce),
                proofs.iter().map(|p| &p.user_id).collect::<Vec<_>>(),
                names
            ]);
            Some(hex::encode(
                crate::dm::seal(
                    &self.node.identity,
                    &device.x25519_pub,
                    body.to_string().as_bytes(),
                )
                .map_err(|_| {
                    super::NodeError::Authorization("phone projection unavailable".into())
                })?,
            ))
        } else {
            None
        };
        let records: Vec<_> = proofs
            .into_iter()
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
            .collect();
        self.require_certified(device)?;
        let mut offices = self.offices.clone();
        let gateways = self.node.phone_gateways(&mut offices);
        *self.directory_offices.lock().expect("office directory") =
            (offices.clone(), discovered.clone());
        append_lan_offices(&mut offices, discovered, &self.node);
        let offices = serde_json::to_value(offices).expect("office metadata");
        let projection = serde_json::json!([
            "mesh-talk-phone-gateways-v2",
            hex::encode(nonce),
            gateways,
            offices
        ]);
        let proof = self.node.identity.sign(projection.to_string().as_bytes());
        let page = serde_json::json!([
            "mesh-talk-phone-page-v1",
            hex::encode(nonce),
            after,
            next,
            records.iter().map(|r| &r["user_id"]).collect::<Vec<_>>()
        ]);
        let page_proof = self.node.identity.sign(page.to_string().as_bytes());
        Ok(
            serde_json::json!({"noteLinks":note_links,"availability":availability,"remarks":sealed_remarks,"next":next,"pageProof":hex::encode(page_proof),"records":records,"gateways":gateways,"offices":offices,"gatewayProof":hex::encode(proof)}),
        )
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
            self.require_certified(&public)?;
            if !author.verify()
                || author.account_id().as_deref() != Some(&self.node.account_id())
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
                .filter(|p| matches_browser_route(p, &proof))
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
fn matches_browser_route(peer: &crate::discovery::PeerRecord, proof: &Announce) -> bool {
    peer.public == proof.public() && !peer.post_office && peer.account_id == proof.account_id()
}

#[test]
fn browser_route_requires_a_matching_non_office_device_and_account() {
    use crate::identity::{account::Account, device::DeviceIdentity};
    let device = DeviceIdentity::generate();
    let account = Account::generate();
    let proof = Announce::new_with_account(&device, &account, "recipient", 1234);
    let mut peer = crate::discovery::PeerRecord {
        public: device.public(),
        addr: "127.0.0.1:1234".parse().unwrap(),
        routes: Vec::new(),
        name: "recipient".into(),
        post_office: false,
        account_id: proof.account_id(),
        last_seen: std::time::Instant::now(),
    };
    assert!(matches_browser_route(&peer, &proof));
    peer.post_office = true;
    assert!(!matches_browser_route(&peer, &proof));
    peer.post_office = false;
    peer.public = DeviceIdentity::generate().public();
    assert!(!matches_browser_route(&peer, &proof));
    peer.public = device.public();
    peer.account_id = None;
    assert!(!matches_browser_route(&peer, &proof));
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
        && event.verify_signed_event()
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
                    crate::discovery::announce::same_verified_contents(&prior, &author)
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
