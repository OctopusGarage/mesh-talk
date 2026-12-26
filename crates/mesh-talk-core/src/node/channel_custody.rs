//! Locally encrypted evidence that an authenticated channel member reported durable
//! possession of an exact event. These are historical custody confirmations, not
//! delivery or read receipts; a peer can later delete its copy or lose its device.
//! Revocations use a reserved `!` prefix so old records remain readable.

#[cfg(test)]
use crate::eventlog::LogError;
use crate::eventlog::event::EventId;
#[cfg(test)]
use crate::storage::record_log::EncryptedRecordLog;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

mod indexed;
pub(in crate::node) use indexed::{IndexedChannelCustodyStore, RepairPeerPage};

const MAGIC: &[u8; 6] = b"MTCUST";

#[derive(Clone, Serialize, Deserialize)]
struct CustodyRecord {
    event: EventId,
    peer: String,
}

#[cfg(test)]
pub struct ChannelCustodyStore {
    file: EncryptedRecordLog<CustodyRecord>,
    confirmed: HashMap<EventId, HashSet<String>>,
    observations: BTreeMap<(EventId, String), bool>,
}

#[cfg(test)]
impl ChannelCustodyStore {
    pub fn open(path: &Path, password: &str) -> Result<Self, LogError> {
        let (file, records) = EncryptedRecordLog::<CustodyRecord>::open(path, password, MAGIC)?;
        let mut confirmed: HashMap<EventId, HashSet<String>> = HashMap::new();
        let mut observations = BTreeMap::new();
        for row in records {
            if let Some(peer) = row.peer.strip_prefix('!') {
                observations.insert((row.event, peer.to_owned()), false);
                confirmed.entry(row.event).or_default().remove(peer);
            } else {
                observations.insert((row.event, row.peer.clone()), true);
                confirmed.entry(row.event).or_default().insert(row.peer);
            }
        }
        Ok(Self {
            file,
            confirmed,
            observations,
        })
    }

    pub fn peers(&self, event: EventId) -> HashSet<String> {
        self.confirmed.get(&event).cloned().unwrap_or_default()
    }

    pub(in crate::node) fn observations_after(
        &self,
        after: Option<&(EventId, String)>,
    ) -> Vec<((EventId, String), bool)> {
        use std::ops::Bound::{Excluded, Unbounded};
        self.observations
            .range((after.map_or(Unbounded, Excluded), Unbounded))
            .take(32)
            .map(|(key, value)| (key.clone(), *value))
            .collect()
    }

    pub fn confirm(&mut self, event: EventId, peer: &str) -> Result<(), LogError> {
        debug_assert!(!peer.starts_with('!'));
        if self
            .confirmed
            .get(&event)
            .is_some_and(|set| set.contains(peer))
        {
            return Ok(());
        }
        self.file.append(&CustodyRecord {
            event,
            peer: peer.to_owned(),
        })?;
        self.observations.insert((event, peer.to_owned()), true);
        self.confirmed
            .entry(event)
            .or_default()
            .insert(peer.to_owned());
        Ok(())
    }

    /// A fresh authenticated probe reported that the member no longer holds
    /// this event. Append the revocation before changing the in-memory view.
    pub fn revoke(&mut self, event: EventId, peer: &str) -> Result<(), LogError> {
        if !self
            .confirmed
            .get(&event)
            .is_some_and(|set| set.contains(peer))
        {
            return Ok(());
        }
        self.file.append(&CustodyRecord {
            event,
            peer: format!("!{peer}"),
        })?;
        self.observations.insert((event, peer.to_owned()), false);
        if let Some(set) = self.confirmed.get_mut(&event) {
            set.remove(peer);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn participant_warm_open_does_not_replay_retained_custody() {
        use crate::{discovery::Roster, identity::device::DeviceIdentity, node::Node};
        use std::sync::{Arc, Mutex};
        for count in [128_u64, 512] {
            let dir = tempfile::tempdir().unwrap();
            let secret = DeviceIdentity::generate().secret_bytes();
            let open = || {
                let (dm, _) = tokio::sync::mpsc::unbounded_channel();
                let (channel, _) = tokio::sync::mpsc::unbounded_channel();
                let (file, _) = tokio::sync::mpsc::unbounded_channel();
                Node::open(
                    DeviceIdentity::from_secret_bytes(secret.0, secret.1),
                    Arc::new(Mutex::new(Roster::default())),
                    dm,
                    channel,
                    file,
                    &dir.path().join("messages.log"),
                    &dir.path().join("sent.log"),
                    "pw",
                )
                .unwrap()
            };
            let id = |n: u64| {
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&n.to_be_bytes());
                EventId::new(bytes)
            };
            let node = open();
            for n in 0..count {
                node.channel_custody
                    .lock()
                    .unwrap()
                    .confirm(id(n), "bob")
                    .unwrap();
            }
            node.channel_custody
                .lock()
                .unwrap()
                .revoke(id(0), "bob")
                .unwrap();
            node.close_profile().unwrap();
            let node = open();
            let custody = node.channel_custody.lock().unwrap();
            assert_eq!(
                custody.replayed_records, 0,
                "warm participant open replayed {count} custody records"
            );
            assert!(custody.peers(id(0)).unwrap().is_empty());
            assert!(custody.peers(id(count - 1)).unwrap().contains("bob"));
            assert_eq!(custody.observations_after(None).unwrap().len(), 32);
            let page = custody
                .observations_after(Some(&(id(count - 34), "bob".into())))
                .unwrap();
            assert_eq!(page.len(), 32);
            assert_eq!(page.first().unwrap().0.0, id(count - 33));
            assert_eq!(page.last().unwrap().0.0, id(count - 2));
        }
    }

    #[tokio::test]
    async fn custody_repair_page_rechecks_mutations_and_never_consumes_partial_sets() {
        use crate::{
            discovery::Announce,
            identity::{account::Account, device::DeviceIdentity},
            node::test_support::node_with_files,
            storage::database::observations::READ_GUARDS,
        };
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let mut store = node.channel_custody.lock().unwrap();
        let keys: Vec<_> = (0..16u8)
            .map(|i| (u64::from(i), EventId::new([i; 32])))
            .collect();
        let a = keys[0].1;
        let b = keys[15].1;
        store.confirm(a, "alice").unwrap();
        store.confirm(b, "bob").unwrap();
        let before = READ_GUARDS.get();
        let mut page = store.repair_page(&keys).unwrap();
        for &(_, id) in &keys {
            let peers = store.repair_peers(&mut page, id).unwrap();
            if id == a || id == b {
                assert_eq!(
                    peers,
                    HashSet::from([if id == a { "alice" } else { "bob" }.to_owned()])
                );
            } else {
                assert!(peers.is_empty());
            }
        }
        assert_eq!(READ_GUARDS.get() - before, 1);
        assert!(store.repair_page(&[(0, a); 17]).is_err());
        let mut page = store.repair_page(&keys).unwrap();
        store.revoke(a, "alice").unwrap();
        store.confirm(b, "carol").unwrap();
        assert!(store.repair_peers(&mut page, a).unwrap().is_empty());
        assert_eq!(store.repair_peers(&mut page, b).unwrap().len(), 2);
        // Force the bounded query to overflow. Even the last holder must survive.
        for i in 0..255 {
            store.confirm(b, &format!("peer-{i}")).unwrap();
        }
        let mut page = store.repair_page(&keys).unwrap();
        assert_eq!(store.repair_peers(&mut page, b).unwrap().len(), 257);
    }

    #[tokio::test]
    async fn participant_import_keeps_latest_positive_and_negative_custody() {
        use crate::{discovery::Roster, identity::device::DeviceIdentity, node::Node};
        use std::sync::{Arc, Mutex};
        let dir = tempfile::tempdir().unwrap();
        let a = EventId::new([7; 32]);
        let b = EventId::new([8; 32]);
        {
            let mut legacy =
                ChannelCustodyStore::open(&dir.path().join("channel.custody"), "pw").unwrap();
            legacy.confirm(a, "bob").unwrap();
            legacy.revoke(a, "bob").unwrap();
            legacy.confirm(a, "bob").unwrap();
            legacy.confirm(b, "carol").unwrap();
            legacy.revoke(b, "carol").unwrap();
        }
        let secret = DeviceIdentity::generate().secret_bytes();
        let open = || {
            let (dm, _) = tokio::sync::mpsc::unbounded_channel();
            let (messages, _) = tokio::sync::mpsc::unbounded_channel();
            let (files, _) = tokio::sync::mpsc::unbounded_channel();
            Node::open(
                DeviceIdentity::from_secret_bytes(secret.0, secret.1),
                Arc::new(Mutex::new(Roster::default())),
                dm,
                messages,
                files,
                &dir.path().join("messages.log"),
                &dir.path().join("sent.log"),
                "pw",
            )
            .unwrap()
        };
        for warm in [false, true] {
            let node = open();
            {
                let custody = node.channel_custody.lock().unwrap();
                assert_eq!(custody.replayed_records, if warm { 0 } else { 5 });
                assert_eq!(custody.peers(a).unwrap(), HashSet::from(["bob".to_owned()]));
                assert!(custody.peers(b).unwrap().is_empty());
                assert_eq!(
                    custody.observations_after(None).unwrap(),
                    vec![((a, "bob".into()), true), ((b, "carol".into()), false)]
                );
            }
            node.close_profile().unwrap();
        }
    }

    #[test]
    fn confirmations_are_distinct_and_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custody.log");
        let event = EventId::new([7; 32]);
        let mut store = ChannelCustodyStore::open(&path, "pw").unwrap();
        store.confirm(event, "bob").unwrap();
        store.confirm(event, "bob").unwrap();
        store.confirm(event, "carol").unwrap();
        assert_eq!(store.peers(event).len(), 2);
        drop(store);
        let store = ChannelCustodyStore::open(&path, "pw").unwrap();
        assert_eq!(store.peers(event).len(), 2);
        assert!(store.peers(EventId::new([8; 32])).is_empty());
    }

    #[test]
    fn negative_recheck_revokes_old_confirmation_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custody.log");
        let event = EventId::new([7; 32]);
        let mut store = ChannelCustodyStore::open(&path, "pw").unwrap();
        store.confirm(event, "bob").unwrap();
        store.revoke(event, "bob").unwrap();
        drop(store);
        let mut store = ChannelCustodyStore::open(&path, "pw").unwrap();
        assert!(store.peers(event).is_empty());
        assert_eq!(
            store.observations_after(None),
            vec![((event, "bob".into()), false)]
        );
        store.confirm(event, "bob").unwrap();
        assert_eq!(store.peers(event).len(), 1);
    }
}
