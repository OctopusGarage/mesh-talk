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

impl Discovery {
    pub(super) async fn lookup(&self, node: &Node, known: &[OfficeHint]) -> Batch {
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
            .take(super::LAN_OFFICE_LIMIT)
            .collect();
        peers.sort_by_key(|peer| peer.0.ed25519_pub);
        if let Some((at, prior, batch)) = &*cache
            && prior == &peers
            && batch.generation == generation
            && at.elapsed() < Duration::from_secs(30)
        {
            return batch.clone();
        }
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
    use std::net::Ipv4Addr;

    #[tokio::test]
    async fn signed_contacts_paginate_beyond_one_watch_batch() {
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
        for i in 0..67 {
            let account = Account::generate();
            let identity = DeviceIdentity::generate();
            let proof = Announce::new_with_account(&identity, &account, &format!("Peer {i}"), 1234);
            desktop.roster.lock().unwrap().update(
                &proof,
                Ipv4Addr::LOCALHOST.into(),
                &desktop.user_id(),
            );
        }
        let mut after = String::new();
        let mut ids = std::collections::HashSet::new();
        for expected in [64, 3] {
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
            for row in rows {
                assert!(ids.insert(row["user_id"].as_str().unwrap().to_owned()));
            }
            after = page["next"].as_str().unwrap_or_default().to_owned();
        }
        assert!(after.is_empty());
        assert_eq!(ids.len(), 67);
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
        let bad = OfficeListener::new(Ipv4Addr::LOCALHOST, "other.local", 8878, &ca);
        assert!(Candidate(pin.clone(), addr).parse(&bad.reply).is_none());
        let store = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(dir.path()).unwrap(),
            &dir.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let endpoint = IndexedRelayEndpoint::new(store, None, None).with_lan_listener(Some(
            OfficeListener::new(Ipv4Addr::LOCALHOST, "lan.local", 8878, &ca),
        ));
        let serving = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let channel = SecureChannel::accept(socket, &relay).await.unwrap();
            endpoint
                .serve_tcp_connection_checked(channel, &relay)
                .await
                .unwrap();
        });
        let first = contacts().await;
        let mut combined = configured.clone();
        combined.as_array_mut().unwrap().push(
            serde_json::json!({"url":"https://lan.local:8878","key":hex::encode(pin.ed25519_pub),"root":expected})
        );
        assert_eq!(first, combined);
        serving.await.unwrap();
        assert_eq!(contacts().await, first);
        desktop.set_post_office_enabled(false);
        assert_eq!(contacts().await, configured);
        desktop.set_post_office_enabled(true);
        desktop.roster.lock().unwrap().evict_stale(Duration::ZERO);
        assert_eq!(contacts().await, configured);
    }
}
