//! Demand-only LAN listener discovery for an enrolled phone.
use super::{Node, OfficeHint, PublicIdentity, account};
use crate::discovery::roster::{PUBLIC_PRESENCE_TTL, RouteSource};
use crate::lan_https::OFFICE_QUERY;
use futures_util::{StreamExt, stream};
use std::{
    net::SocketAddr,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

pub(super) fn encode_root(bytes: &[u8]) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use sha2::{Digest, Sha256};
    format!(
        "{}.{}",
        hex::encode(Sha256::digest(bytes)),
        URL_SAFE_NO_PAD.encode(bytes)
    )
}

#[derive(Clone, PartialEq, Eq)]
struct Candidate(PublicIdentity, SocketAddr);

impl Candidate {
    fn from_lan(peer: &crate::discovery::PeerRecord) -> Option<Self> {
        let route = peer.routes.iter().find(|route| {
            let std::net::IpAddr::V4(ip) = route.addr.ip().to_canonical() else {
                return false;
            };
            route.source == RouteSource::Lan
                && route.last_seen.elapsed() < PUBLIC_PRESENCE_TTL
                && (ip.is_private() || ip.is_loopback())
        })?;
        Some(Self(peer.public.clone(), route.addr))
    }

    fn live(&self, node: &Node) -> bool {
        let id = self.0.user_id();
        node.roster
            .lock()
            .expect("roster")
            .get(&id)
            .is_some_and(|p| {
                p.post_office
                    && p.public == self.0
                    && p.routes.iter().any(|r| {
                        r.addr == self.1
                            && r.source == RouteSource::Lan
                            && r.last_seen.elapsed() < PUBLIC_PRESENCE_TTL
                    })
            })
    }

    async fn query(&self, node: &Node, generation: u64) -> Option<OfficeHint> {
        let allowed = || {
            generation == node.privacy.generation.load(Ordering::Acquire)
                && self.live(node)
                && node.relay_allowed(&self.0)
        };
        if !allowed() {
            return None;
        }
        let mut channel = node.privacy_dial(self.1, &self.0).await.ok()?;
        channel
            .send_if(OFFICE_QUERY, |commit| {
                if !allowed() {
                    return Err(crate::transport::TransportError::AdmissionDenied);
                }
                commit()
            })
            .await
            .ok()?;
        let reply = channel.recv().await.ok()?;
        if !allowed() {
            return None;
        }
        self.parse(&reply)
    }

    fn parse(&self, reply: &[u8]) -> Option<OfficeHint> {
        if reply.len() > 900 {
            return None;
        }
        let end = reply.iter().position(|b| *b == b'\n')?;
        let origin = std::str::from_utf8(&reply[..end]).ok()?;
        let url = crate::browser_gateway::https_origin(origin).ok()?;
        if url.origin().ascii_serialization() != origin || url.port()? < 1024 {
            return None;
        }
        let root = encode_root(&reply[end + 1..]);
        account::valid_root(&url, Some(&root))?;
        Some(OfficeHint {
            url: origin.to_owned(),
            key: hex::encode(self.0.ed25519_pub),
            root: Some(root),
        })
    }
}

#[derive(Default, Clone)]
pub(super) struct Batch {
    generation: u64,
    replies: Vec<(Candidate, OfficeHint)>,
}

impl Batch {
    pub(super) fn current(self, node: &Node) -> Vec<OfficeHint> {
        if self.generation != node.privacy.generation.load(Ordering::Acquire) {
            return vec![];
        }
        self.replies
            .into_iter()
            .filter_map(|(peer, hint)| {
                (peer.live(node) && node.relay_allowed(&peer.0)).then_some(hint)
            })
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Discovery {
    cache: tokio::sync::Mutex<Option<(Instant, Vec<Candidate>, Batch)>>,
}

const MAX_LISTENERS: usize = 32;
impl Discovery {
    pub(super) async fn lookup(&self, node: &Node, known: &[OfficeHint], limit: usize) -> Batch {
        if !node.post_office_enabled.load(Ordering::Acquire) {
            return Batch::default();
        }
        let mut cache = self.cache.lock().await;
        let generation = node.privacy.generation.load(Ordering::Acquire);
        let mut peers: Vec<_> = node
            .roster
            .lock()
            .expect("roster")
            .peer_records()
            .filter(|peer| peer.post_office)
            .filter(|peer| {
                let key = hex::encode(peer.public.ed25519_pub);
                !known.iter().any(|hint| hint.key == key)
            })
            .filter_map(Candidate::from_lan)
            .collect();
        peers.sort_by_key(|peer| peer.0.ed25519_pub);
        peers.truncate(MAX_LISTENERS);
        if let Some((at, prior, batch)) = &*cache
            && (prior == &peers || (prior.len() == limit && peers.starts_with(prior)))
            && batch.generation == generation
            && at.elapsed() < Duration::from_secs(30)
        {
            return batch.clone();
        }
        peers.truncate(limit);
        let replies = stream::iter(peers.clone())
            .map(|peer| async move {
                let hint =
                    tokio::time::timeout(Duration::from_millis(200), peer.query(node, generation))
                        .await
                        .ok()??;
                Some((peer, hint))
            })
            .buffer_unordered(2)
            .filter_map(std::future::ready)
            .collect()
            .await;
        let mut batch = Batch {
            generation,
            replies,
        };
        batch.replies.sort_by_key(|(peer, _)| peer.0.ed25519_pub);
        *cache = Some((Instant::now(), peers, batch.clone()));
        batch
    }
}

impl super::BrowserAccess {
    /// A phone can refresh routes without disclosing or enumerating a conversation.
    pub(crate) async fn gateway_directory(
        &self,
        device: &PublicIdentity,
        nonce: [u8; 32],
        signature: [u8; 64],
        known: &str,
        report: Option<&str>,
    ) -> Result<serde_json::Value, super::super::NodeError> {
        use sha2::{Digest, Sha256};
        let payload = match report {
            Some(text) if text.len() <= 256 => format!("{known}\n{text}"),
            Some(_) => {
                return Err(super::super::NodeError::Authorization(
                    "invalid device report".into(),
                ));
            }
            None => known.to_owned(),
        };
        self.authenticate(
            device,
            nonce,
            b"mesh-talk-browser-gateways-v1",
            payload.as_bytes(),
            signature,
        )?;
        let grant = self.granted(device).await?;
        if let Some(info) =
            report.and_then(|text| serde_json::from_str::<super::super::DeviceInfo>(text).ok())
            && let Some(head) =
                self.node
                    .account_document_meta(&super::super::AccountDocumentKey::PhoneGrant {
                        device_id: device.user_id(),
                    })
            && !head.tombstone
            && self
                .verified
                .lock()
                .expect("phone proofs")
                .get(&device.user_id())
                .is_some_and(|(hash, public)| *hash == head.content_hash && public == device)
        {
            let phone = device.clone();
            // A missing display hint must never prevent directory discovery.
            let _ = self
                .node
                .account_blocking(move |node| node.publish_phone_info(&phone, info, head.version()))
                .await;
        }
        drop(grant);
        let discovered = self
            .lan
            .lookup(&self.node, &self.offices, MAX_LISTENERS)
            .await;
        let _grant = self.granted(device).await?;
        let _transition = self.node.privacy.gate.read().await;
        self.require_certified(device)?;
        let mut offices = self.offices.clone();
        let gateways = self.node.phone_gateways(&mut offices);
        *self.directory_offices.lock().expect("office directory") =
            (offices.clone(), discovered.clone());
        super::merge_unique(
            &mut offices,
            discovered.current(&self.node),
            super::CONFIGURED_OFFICE_LIMIT + MAX_LISTENERS,
        );
        let rows = serde_json::json!([gateways, offices]);
        let revision = hex::encode(Sha256::digest(rows.to_string().as_bytes()));
        let data = (known != revision).then_some(rows);
        let proof = serde_json::json!([
            "mesh-talk-phone-directory-v1",
            hex::encode(nonce),
            revision,
            data
        ]);
        let signature = self.node.identity.sign(proof.to_string().as_bytes());
        Ok(serde_json::json!({"revision":revision,"data":data,"signature":hex::encode(signature)}))
    }
}

type SharedRoster = std::sync::Arc<std::sync::Mutex<crate::discovery::Roster>>;
type ListenerCache = (Instant, Vec<Candidate>, Vec<OfficeHint>);

/// The LAN relay never forwards another relay's list. Only fresh, directly
/// authenticated listeners can appear, with no device or account roster.
pub struct LanOfficeDirectory {
    roster: SharedRoster,
    cache: tokio::sync::Mutex<Option<ListenerCache>>,
}

impl LanOfficeDirectory {
    pub fn new(roster: SharedRoster) -> Self {
        Self {
            roster,
            cache: Default::default(),
        }
    }
    fn peers(&self) -> Vec<Candidate> {
        let mut peers: Vec<_> = self
            .roster
            .lock()
            .expect("relay roster")
            .peer_records()
            .filter(|p| p.post_office)
            .filter_map(Candidate::from_lan)
            .collect();
        peers.sort_by_key(|peer| peer.0.ed25519_pub);
        peers.truncate(MAX_LISTENERS);
        peers
    }
    pub async fn notify(&self, tx: &tokio::sync::mpsc::Sender<String>) {
        let mut changes = self
            .roster
            .lock()
            .expect("relay roster")
            .subscribe_changes();
        let mut prior = self.peers();
        while changes.changed().await.is_ok() {
            tokio::time::sleep(Duration::from_millis(500)).await;
            changes.borrow_and_update();
            let next = self.peers();
            if prior != next {
                prior = next;
                if tx.send("directory".into()).await.is_err() {
                    break;
                }
            }
        }
    }
    pub async fn listeners(
        &self,
        identity: &crate::identity::device::DeviceIdentity,
    ) -> Option<serde_json::Value> {
        let mut cache = self.cache.lock().await;
        let peers = self.peers();
        if let Some((at, old, hints)) = &*cache
            && old == &peers
            && at.elapsed() < Duration::from_secs(30)
        {
            return Some(serde_json::json!(hints));
        }
        let mut replies = stream::iter(peers.clone())
            .map(|peer| async move {
                tokio::time::timeout(Duration::from_millis(200), async {
                    let stream = tokio::net::TcpStream::connect(peer.1).await.ok()?;
                    if !crate::lan_https::lan_pair(stream.local_addr().ok()?.ip(), peer.1.ip()) {
                        return None;
                    }
                    let mut transport =
                        crate::transport::SecureChannel::connect(stream, identity, Some(&peer.0))
                            .await
                            .ok()?;
                    transport.send(OFFICE_QUERY).await.ok()?;
                    peer.parse(&transport.recv().await.ok()?)
                })
                .await
                .ok()
                .flatten()
            })
            .buffer_unordered(2)
            .filter_map(std::future::ready)
            .collect::<Vec<_>>()
            .await;
        if peers != self.peers() {
            return None;
        }
        replies.sort_by(|a, b| a.key.cmp(&b.key));
        let rows = serde_json::json!(replies);
        *cache = Some((Instant::now(), peers, replies));
        Some(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
        lan_https::{self, OfficeListener},
        node::{BrowserAccess, account_devices::AccountDevice, account_documents::tests::node},
        postoffice::{IndexedPostOffice, federation::IndexedRelayEndpoint},
        storage::profile::ProfileStorageLease,
        transport::SecureChannel,
    };
    use std::{net::Ipv4Addr, sync::Arc};

    #[tokio::test]
    async fn lan_directory_signals_membership_without_repeating_heartbeats() {
        let roster = SharedRoster::default();
        let directory = LanOfficeDirectory::new(roster.clone());
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let notify = directory.notify(&tx);
        tokio::pin!(notify);
        let relay = DeviceIdentity::generate();
        let announce = Announce::new_post_office(&relay, "Office", 9000);
        let update = || {
            roster
                .lock()
                .unwrap()
                .update(&announce, "127.0.0.1".parse().unwrap(), "local")
        };
        let flow = async {
            tokio::task::yield_now().await;
            update();
            assert_eq!(rx.recv().await.as_deref(), Some("directory"));
            update();
            tokio::time::sleep(Duration::from_millis(650)).await;
            assert!(rx.try_recv().is_err());
            roster.lock().unwrap().evict_stale(Duration::ZERO);
            assert_eq!(rx.recv().await.as_deref(), Some("directory"));
        };
        tokio::select! {
            biased;
            _ = &mut notify => panic!("watch ended"),
            result = tokio::time::timeout(Duration::from_secs(5),flow) => result.unwrap(),
        }
    }

    #[tokio::test]
    async fn signed_contacts_seal_private_remarks_and_reject_stale_or_hidden_edits() {
        let dir = tempfile::tempdir().unwrap();
        let owner = Account::generate();
        let desktop = node(&dir.path().join("desktop"), &owner);
        desktop.set_post_office_enabled(true);
        let phone = DeviceIdentity::generate();
        desktop
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: phone.public(),
                certificate: owner.certify(&phone.public().ed25519_pub),
            })
            .unwrap();
        desktop.grant_phone(&phone.public()).unwrap();
        let mut access = BrowserAccess::open(desktop.clone(), "https://desktop.local").unwrap();
        struct Store(std::sync::Mutex<std::collections::HashMap<String, String>>);
        impl crate::browser_gateway::PhoneRemarks for Store {
            fn snapshot(&self) -> Result<std::collections::HashMap<String, String>, String> {
                Ok(self.0.lock().unwrap().clone())
            }
            fn replace(&self, account: &str, previous: &str, value: &str) -> Result<bool, String> {
                let mut names = self.0.lock().unwrap();
                if names.get(account).map(String::as_str) != Some(previous) {
                    return Ok(false);
                }
                names.insert(account.into(), value.into());
                Ok(true)
            }
            fn subscribe(&self) -> tokio::sync::watch::Receiver<()> {
                tokio::sync::watch::channel(()).1
            }
        }
        let contact = Account::generate();
        let id = contact.account_id();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &contact, "Public", 1234);
        desktop.roster.lock().unwrap().update(
            &proof,
            Ipv4Addr::LOCALHOST.into(),
            &desktop.user_id(),
        );
        let store = Arc::new(Store(std::sync::Mutex::new(
            [
                (id.clone(), "My friend".to_string()),
                ("unknown".to_string(), "Other".to_string()),
            ]
            .into(),
        )));
        access.remarks = Some(store.clone());
        access.exclusions = Some(Arc::new(|_| Ok(Default::default())));
        let gateway = desktop.identity.public();
        let (nonce, _) = access.challenge(&[1; 32]).unwrap();
        let sig = phone.sign(
            &[
                b"mesh-talk-browser-contacts-v1".as_slice(),
                &gateway.ed25519_pub,
                &nonce,
            ]
            .concat(),
        );
        let page = access
            .contacts(&phone.public(), nonce, sig, &Default::default())
            .await
            .unwrap();
        assert!(!page.to_string().contains("My friend"));
        let sealed = hex::decode(page["remarks"].as_str().unwrap()).unwrap();
        assert!(crate::dm::open(&peer, &gateway.x25519_pub, &sealed).is_err());
        let body = crate::dm::open(&phone, &gateway.x25519_pub, &sealed).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!([
                "mesh-talk-phone-remarks-v1",
                hex::encode(nonce),
                [proof.user_id],
                ["My friend"]
            ])
        );
        let edit = async |access: &BrowserAccess, previous: &str, value: &str| {
            let domain = b"mesh-talk-phone-account-v1".as_slice();
            let command = serde_json::json!({"account":id, "target":proof.user_id, "remark":{"previous":previous,"value":value}});
            let sealed = crate::dm::seal(
                &phone,
                &gateway.x25519_pub,
                &[domain, command.to_string().as_bytes()].concat(),
            )
            .unwrap();
            let (nonce, _) = access.challenge(&[9; 32]).unwrap();
            let sig = phone.sign(&[domain, &gateway.ed25519_pub, &nonce, &sealed].concat());
            access
                .account_command(phone.public(), nonce, sealed, sig)
                .await
        };
        edit(&access, "My friend", "New").await.unwrap();
        assert!(matches!(
            edit(&access, "My friend", "Old").await,
            Err(crate::node::NodeError::RequestConflict)
        ));
        assert!(edit(&access, "New", &"a".repeat(257)).await.is_err());
        let hidden = id.clone();
        access.exclusions = Some(Arc::new(move |_| Ok([hidden.clone()].into())));
        assert!(edit(&access, "New", "Hidden").await.is_err());
        assert_eq!(store.0.lock().unwrap().get(&id).unwrap(), "New");
    }

    #[test]
    fn signed_contacts_sparse_refills_keep_the_lookup_batch_across_occasional_hits() {
        use crate::node::browser_access::{CONTACT_PAGE_SIZE, contact_refill_width};
        let mut remaining = CONTACT_PAGE_SIZE + 1;
        let mut width = remaining;
        let mut examined = 0;
        let mut batches = 0;
        while examined < 4096 {
            assert!((1..=128).contains(&width));
            let end = (examined + width).min(4096);
            let accepted = end / 100 - examined / 100;
            examined = end;
            remaining -= accepted;
            width = contact_refill_width(width, accepted, remaining);
            batches += 1;
        }
        assert_eq!(remaining, 25);
        assert_eq!(batches, 33);
        assert_eq!(contact_refill_width(65, 64, 1), 1);
        assert_eq!(contact_refill_width(1, 0, 1), 2);
        assert_eq!(contact_refill_width(4, 2, 2), 2);
    }

    #[tokio::test]
    async fn signed_contacts_verify_warm_offline_misses_once_per_page() {
        use crate::node::{browser_access::DirectoryDevice, queries::take_contact_history_keys};
        use crate::storage::database::observations::READ_GUARDS;
        let dir = tempfile::tempdir().unwrap();
        let desktop = node(&dir.path().join("desktop"), &Account::generate());
        let access = BrowserAccess::open(desktop, "https://desktop.local").unwrap();
        // No roster proofs or legacy bindings. Each absent group contributes
        // one distinct canonical key and cannot enter the signed response.
        let unknown = DeviceIdentity::generate().public();
        let devices = (0..4096)
            .map(|index| DirectoryDevice {
                account: format!("{index:032x}"),
                public: unknown.clone(),
                seen: None,
            })
            .collect::<Vec<_>>();
        let refresh = || {
            take_contact_history_keys();
            let before = READ_GUARDS.get();
            assert!(access.directory_proofs(&devices).unwrap().is_empty());
            assert_eq!(take_contact_history_keys(), devices.len());
            READ_GUARDS.get() - before
        };
        let cold = refresh();
        let warm = refresh();
        eprintln!("sparse signed directory guards cold={cold} warm={warm}");
        assert_eq!(cold, 33);
        assert_eq!(warm, 1);
    }

    #[tokio::test]
    async fn signed_contacts_paginate_beyond_one_watch_batch() {
        use crate::node::{
            MessageBody, browser_access::DirectoryDevice, conversation::dm_conversation_id,
            privacy_routing::FULL_PROOF_READS, queries::take_contact_history_keys,
        };
        let dir = tempfile::tempdir().unwrap();
        let owner = Account::generate();
        let desktop = node(&dir.path().join("desktop"), &owner);
        desktop.set_post_office_enabled(true);
        let phone = DeviceIdentity::generate();
        desktop
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: phone.public(),
                certificate: owner.certify(&phone.public().ed25519_pub),
            })
            .unwrap();
        desktop.grant_phone(&phone.public()).unwrap();
        let access = BrowserAccess::open(desktop.clone(), "https://desktop.local").unwrap();
        let mut devices = Vec::new();
        for i in 0..67 {
            let account = Account::generate();
            let identity = DeviceIdentity::generate();
            let proof = Announce::new_with_account(&identity, &account, format!("Peer {i}"), 1234);
            desktop.roster.lock().unwrap().update(
                &proof,
                Ipv4Addr::LOCALHOST.into(),
                &desktop.user_id(),
            );
            devices.push(DirectoryDevice {
                account: account.account_id(),
                public: identity.public(),
                seen: None,
            });
        }
        let mut after = String::new();
        let mut ids = std::collections::HashSet::new();
        for expected in [64, 3] {
            crate::node::queries::take_contact_history_keys();
            let (nonce, _) = access.challenge(&[5; 32]).unwrap();
            let sig = phone.sign(
                &[
                    b"mesh-talk-browser-contacts-v1".as_slice(),
                    &desktop.identity.public().ed25519_pub,
                    &nonce,
                    after.as_bytes(),
                ]
                .concat(),
            );
            let page = access
                .contacts_page(
                    &phone.public(),
                    nonce,
                    sig,
                    &Default::default(),
                    (!after.is_empty()).then_some(after.as_str()),
                )
                .await
                .unwrap();
            let rows = page["records"].as_array().unwrap();
            assert_eq!(rows.len(), expected);
            assert_eq!(
                crate::node::queries::take_contact_history_keys(),
                0,
                "valid roster proofs already fill this page or exhaust the suffix"
            );
            for row in rows {
                assert!(ids.insert(row["user_id"].as_str().unwrap().to_owned()));
            }
            after = page["next"].as_str().unwrap_or_default().to_owned();
        }
        assert!(after.is_empty());
        assert_eq!(ids.len(), 67);

        // Reuse the verified devices offline. Calls cover the first 64 rows
        // and the continuation is known only by its legacy transcript.
        desktop.roster.lock().unwrap().evict_stale(Duration::ZERO);
        devices.sort_by(|a, b| a.account.cmp(&b.account));
        desktop
            .account_documents
            .lock()
            .unwrap()
            .call_accounts
            .extend(devices[..64].iter().map(|d| d.account.clone()));
        for d in &devices[64..66] {
            desktop
                .sentlog
                .lock()
                .unwrap()
                .record(
                    dm_conversation_id(&desktop.identity.public(), &d.public),
                    1,
                    10,
                    &MessageBody::new(b"legacy".to_vec(), None).encode(),
                )
                .unwrap();
        }
        let _grant = access.granted(&phone.public()).await.unwrap();
        let _transition = desktop.privacy.gate.read().await;
        take_contact_history_keys();
        let first = desktop
            .accounts_with_ever_history(std::slice::from_ref(&devices[64].account))
            .unwrap();
        assert!(first.contains(&devices[64].account));
        let one = take_contact_history_keys();
        assert!(one > 1);
        let page = access.directory_proofs(&devices).unwrap();
        assert_eq!(page.len(), 65);
        assert_eq!(page[64].public(), devices[64].public);
        assert_eq!(take_contact_history_keys(), one, "no keys past lookahead");

        // Losing one call must fill the gap from the next group without
        // rebuilding legacy device bindings for every batch.
        desktop
            .account_documents
            .lock()
            .unwrap()
            .call_accounts
            .remove(&devices[0].account);
        FULL_PROOF_READS.set(0);
        let page = access.directory_proofs(&devices).unwrap();
        assert_eq!(page.len(), 65);
        assert_eq!(page[0].public(), devices[1].public);
        assert_eq!(page[64].public(), devices[65].public);
        assert_eq!(take_contact_history_keys(), 3 * one);
        assert_eq!(FULL_PROOF_READS.replace(0), 1);
    }

    #[tokio::test]
    async fn signed_contacts_keep_verified_history_without_routes_and_respect_host_policy() {
        let dir = tempfile::tempdir().unwrap();
        let owner = Account::generate();
        let desktop = node(&dir.path().join("desktop"), &owner);
        let phone = DeviceIdentity::generate();
        desktop
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: phone.public(),
                certificate: owner.certify(&phone.public().ed25519_pub),
            })
            .unwrap();
        desktop.grant_phone(&phone.public()).unwrap();
        let mut access = BrowserAccess::open(desktop.clone(), "https://desktop.local").unwrap();
        use crate::node::queries::take_contact_history_keys;

        let history = Account::generate();
        let unknown = Account::generate();
        for account in [&history, &history, &unknown] {
            let proof = Announce::new_with_account(
                &DeviceIdentity::generate(),
                account,
                "Peer".to_owned(),
                1234,
            );
            desktop.roster.lock().unwrap().update(
                &proof,
                Ipv4Addr::LOCALHOST.into(),
                &desktop.user_id(),
            );
        }
        desktop
            .account_documents
            .lock()
            .unwrap()
            .call_accounts
            .insert(history.account_id());
        desktop.roster.lock().unwrap().evict_stale(Duration::ZERO);
        assert!(desktop.cached_routing_peers().is_empty());
        let read = async |access: &BrowserAccess| {
            let (nonce, _) = access.challenge(&[9; 32]).unwrap();
            let sig = phone.sign(
                &[
                    b"mesh-talk-browser-availability-v1".as_slice(),
                    &desktop.identity.public().ed25519_pub,
                    &nonce,
                ]
                .concat(),
            );
            access
                .contacts_page_options(&phone.public(), nonce, sig, &Default::default(), None, true)
                .await
        };
        // A call already qualifies both fallback devices. A missing live
        // proof must not remove the second, valid historical device.
        {
            use crate::node::browser_access::DirectoryDevice;
            let _grant = access.granted(&phone.public()).await.unwrap();
            let _transition = desktop.privacy.gate.read().await;
            let fallback = desktop
                .historical_dm_peers()
                .into_iter()
                .find(|proof| proof.account_id() == Some(history.account_id()))
                .unwrap();
            take_contact_history_keys();
            let selected = access
                .directory_proofs(&[
                    DirectoryDevice {
                        account: history.account_id(),
                        public: DeviceIdentity::generate().public(),
                        seen: Some(std::time::Instant::now()),
                    },
                    DirectoryDevice {
                        account: history.account_id(),
                        public: fallback.public(),
                        seen: None,
                    },
                ])
                .unwrap();
            assert_eq!(selected.len(), 1);
            assert_eq!(selected[0].public(), fallback.public());
            assert_eq!(take_contact_history_keys(), 0);
        }
        // Only the discovery-only peer requires canonical and legacy keys.
        let ids = [history.account_id(), unknown.account_id()];
        take_contact_history_keys();
        assert_eq!(
            desktop.accounts_with_ever_history(&ids).unwrap(),
            std::collections::HashSet::from([history.account_id()])
        );
        let expected = take_contact_history_keys();
        assert!(expected >= 2);
        let page = read(&access).await.unwrap();
        assert_eq!(take_contact_history_keys(), expected);
        let rows = page["records"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["online"], false);

        // Only the authorized phone can open the scoped presence grant.
        let cipher = hex::decode(page["availability"].as_str().unwrap()).unwrap();
        let source = desktop.identity.public().x25519_pub;
        let payload = crate::dm::open(&phone, &source, &cipher).unwrap();
        assert!(crate::dm::open(&DeviceIdentity::generate(), &source, &cipher).is_err());
        let data: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        let through = data[2].as_u64().unwrap();
        let publisher = hex::encode(owner.public().ed25519_pub);
        use mesh_talk_protocol::mailbox::browser::availability::{
            availability_reference, grant_text, verify_availability_grant,
        };
        let tag = availability_reference(
            &publisher,
            &hex::encode(history.public().ed25519_pub),
            through,
        );
        assert_eq!(data[3][0][0], tag);
        let signed = grant_text(
            &publisher,
            &hex::encode(phone.public().ed25519_pub),
            data[1].as_str().unwrap(),
            through,
            &tag,
            "ps",
        );
        assert!(verify_availability_grant(
            through - 1,
            &signed,
            data[3][0][1].as_str().unwrap()
        ));
        assert!(!verify_availability_grant(
            through,
            &signed,
            data[3][0][1].as_str().unwrap()
        ));
        // A signed cursor past both accounts must do no history work.
        let after = ids.iter().max().unwrap().as_str();
        let (nonce, _) = access.challenge(&[9; 32]).unwrap();
        let sig = phone.sign(
            &[
                b"mesh-talk-browser-contacts-v1".as_slice(),
                &desktop.identity.public().ed25519_pub,
                &nonce,
                after.as_bytes(),
            ]
            .concat(),
        );
        let page = access
            .contacts_page(
                &phone.public(),
                nonce,
                sig,
                &Default::default(),
                Some(after),
            )
            .await
            .unwrap();
        assert_eq!(page["records"], serde_json::json!([]));
        assert_eq!(take_contact_history_keys(), 0);

        let hidden = history.account_id();
        access.exclusions = Some(Arc::new(move |_| Ok([hidden.clone()].into())));
        assert_eq!(
            read(&access).await.unwrap()["records"],
            serde_json::json!([])
        );
        assert_eq!(take_contact_history_keys(), expected);
        access.exclusions = Some(Arc::new(|_| Err("unavailable".into())));
        assert!(read(&access).await.is_err());
        assert_eq!(take_contact_history_keys(), 0);
    }

    #[tokio::test]
    async fn signed_contacts_discover_only_live_lan_offices_and_recheck_policy() {
        let dir = tempfile::tempdir().unwrap();
        let owner = Account::generate();
        let desktop = node(&dir.path().join("desktop"), &owner);
        desktop.set_post_office_enabled(true);
        let phone = DeviceIdentity::generate();
        desktop
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: phone.public(),
                certificate: owner.certify(&phone.public().ed25519_pub),
            })
            .unwrap();
        desktop.grant_phone(&phone.public()).unwrap();
        let mut access = BrowserAccess::open(desktop.clone(), "https://desktop.local").unwrap();
        // A full configured list must not crowd out nearby listeners.
        access.offices = (0..8)
            .map(|i| OfficeHint {
                url: format!("https://office{i}.example"),
                key: hex::encode([i; 32]),
                root: None,
            })
            .collect();
        let configured = serde_json::to_value(&access.offices).unwrap();
        let contacts = async || {
            let (nonce, _) = access.challenge(&[6; 32]).unwrap();
            let sig = phone.sign(
                &[
                    b"mesh-talk-browser-contacts-v1".as_slice(),
                    &desktop.identity.public().ed25519_pub,
                    &nonce,
                ]
                .concat(),
            );
            access
                .contacts(&phone.public(), nonce, sig, &Default::default())
                .await
                .unwrap()["offices"]
                .clone()
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let relay = DeviceIdentity::generate();
        let pin = relay.public();
        let announce = Announce::new_post_office(&relay, "Local", addr.port());
        desktop
            .roster
            .lock()
            .unwrap()
            .update_routed(&announce, addr.ip(), &desktop.user_id());
        assert_eq!(contacts().await, configured);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), listener.accept())
                .await
                .is_err()
        );
        desktop.roster.lock().unwrap().evict_stale(Duration::ZERO);
        desktop
            .roster
            .lock()
            .unwrap()
            .update(&announce, addr.ip(), &desktop.user_id());
        let (_, ca) = lan_https::identity(&dir.path().join("ca"), "lan.local").unwrap();
        let expected = encode_root(&ca);
        let bad = OfficeListener::new("other.local", 8878, &ca);
        assert!(Candidate(pin.clone(), addr).parse(&bad.reply).is_none());
        let store = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(dir.path()).unwrap(),
            &dir.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let endpoint = IndexedRelayEndpoint::new(store, None, None)
            .with_lan_listener(Some(OfficeListener::new("lan.local", 8878, &ca)));
        let serving = tokio::spawn(async move {
            for _ in 0..2 {
                let (socket, _) = listener.accept().await.unwrap();
                let channel = SecureChannel::accept(socket, &relay).await.unwrap();
                endpoint
                    .serve_tcp_connection_checked(channel, &relay)
                    .await
                    .unwrap();
            }
        });
        let first = contacts().await;
        let mut combined = configured.clone();
        combined.as_array_mut().unwrap().push(
            serde_json::json!({"url":"https://lan.local:8878","key":hex::encode(pin.ed25519_pub),"root":expected})
        );
        assert_eq!(first, combined);
        let read = async |known: String| {
            let (nonce, _) = access.challenge(&[7; 32]).unwrap();
            let signature = phone.sign(
                &[
                    b"mesh-talk-browser-gateways-v1".as_slice(),
                    &desktop.identity.public().ed25519_pub,
                    &nonce,
                    known.as_bytes(),
                ]
                .concat(),
            );
            let reply = access
                .gateway_directory(&phone.public(), nonce, signature, &known, None)
                .await
                .unwrap();
            assert!(
                access
                    .gateway_directory(&phone.public(), nonce, signature, &known, None)
                    .await
                    .is_err()
            );
            reply
        };
        let response = read(String::new()).await;
        assert_eq!(response["data"][1], combined);
        let revision = response["revision"].as_str().unwrap().to_string();
        assert!(read(revision.clone()).await["data"].is_null());
        let lan = LanOfficeDirectory::new(desktop.roster.clone());
        let observer = DeviceIdentity::generate();
        let nearby = lan.listeners(&observer).await.unwrap();
        assert_eq!(nearby, serde_json::json!([combined[8]]));
        assert_eq!(lan.listeners(&observer).await.unwrap(), nearby);
        tokio::time::timeout(Duration::from_secs(3), serving)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(contacts().await, first);
        desktop.set_post_office_enabled(false);
        assert_eq!(contacts().await, configured);
        desktop.set_post_office_enabled(true);
        desktop.roster.lock().unwrap().evict_stale(Duration::ZERO);
        assert_eq!(
            lan.listeners(&observer).await.unwrap(),
            serde_json::json!([])
        );
        assert_eq!(read(revision).await["data"][1], configured);
        assert_eq!(contacts().await, configured);
    }
}
