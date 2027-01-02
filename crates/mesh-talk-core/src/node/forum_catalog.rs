//! Best-effort content-free invalidation, following a reader's explicit first
//! page request. A change consumes the subscription. Refresh takes a new one.
use super::{Node, forum::ForumLink};
use crate::transport::SecureChannel;
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::{Notify, broadcast},
};

const MAX_PEERS: usize = 64;

#[derive(Default)]
struct Readers {
    // Baseline is captured before reading the first page to avoid lost edits
    // between that read and the optional registration at the end of the exchange.
    waiting: VecDeque<(String, u64)>,
    expected_authors: VecDeque<String>,
}

type StreamPeer = ([u8; 32], [u8; 32]);
const MAX_SCAN_POSITIONS: usize = 1024;

// Evict before inserting so the first overflow cannot double the deque's
// backing allocation for the rest of the session.
fn remember_scan<T>(scans: &mut VecDeque<(StreamPeer, T)>, key: StreamPeer, scan: T) {
    scans.retain(|(k, _)| *k != key);
    if scans.len() == MAX_SCAN_POSITIONS {
        scans.pop_back();
    }
    scans.push_front((key, scan));
}

#[derive(Clone, Copy, Default)]
pub(in crate::node) struct RelayScan {
    pub epoch: u64,
    pub privacy: u64,
    pub network: u64,
    pub kind: mesh_talk_protocol::forum::discussion::selective::relay::Kind,
    pub after: Option<[u8; 32]>,
    // Hints for this scan only. Neither is evidence of peer possession.
    pub dense: bool,
    pub saw_removal: bool,
    pub finished: Option<[u8; 16]>,
}

/// Disposable scheduling only. An interrupted sweep can always restart
/// from the first actor and the receiver's durable, verified prefixes.
#[derive(Clone, Copy, Default)]
pub(super) struct ActorScan {
    pub after: Option<[u8; 32]>,
    pub revisit: bool,
    pub finished: Option<[u8; 16]>,
}

#[cfg(test)]
pub(super) type ObservedDiscussionTurn = (Option<super::DiscussionTurn>, bool);

pub(super) struct ForumCatalog {
    actor_scans: Mutex<VecDeque<(StreamPeer, ActorScan)>>,
    relay_scans: Mutex<VecDeque<(StreamPeer, RelayScan)>>,
    generation: AtomicU64,
    sharing_epoch: AtomicU64,
    pub(super) discussion_epoch: AtomicU64,
    pub(super) discussion_changed: Notify,
    #[cfg(test)]
    pub(super) discussion_turns:
        std::sync::OnceLock<tokio::sync::mpsc::Sender<ObservedDiscussionTurn>>,
    pub(super) authorization: std::sync::OnceLock<Option<tokio::sync::watch::Receiver<()>>>,
    readers: Mutex<Readers>,
    changed: Notify,
    hints: broadcast::Sender<String>,
}

impl Default for ForumCatalog {
    fn default() -> Self {
        Self {
            actor_scans: Mutex::default(),
            relay_scans: Mutex::default(),
            generation: AtomicU64::new(0),
            sharing_epoch: AtomicU64::new(0),
            discussion_epoch: AtomicU64::new(0),
            discussion_changed: Notify::new(),
            #[cfg(test)]
            discussion_turns: Default::default(),
            authorization: Default::default(),
            readers: Mutex::default(),
            changed: Notify::new(),
            hints: broadcast::channel(MAX_PEERS).0,
        }
    }
}

impl ForumCatalog {
    pub(super) fn relay_scan(&self, key: StreamPeer) -> Option<RelayScan> {
        self.relay_scans
            .lock()
            .expect("relay scans")
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
    }

    pub(super) fn advance_relay(&self, key: StreamPeer, scan: RelayScan) {
        let mut scans = self.relay_scans.lock().expect("relay scans");
        remember_scan(&mut scans, key, scan);
    }

    pub(super) fn actor_scan(&self, key: StreamPeer) -> ActorScan {
        self.actor_scans
            .lock()
            .expect("discussion scans")
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
            .unwrap_or_default()
    }
    pub(super) fn advance_actors(&self, key: StreamPeer, scan: ActorScan) {
        let mut scans = self.actor_scans.lock().expect("discussion scans");
        remember_scan(&mut scans, key, scan);
    }

    pub(super) fn sharing_epoch(&self) -> u64 {
        self.sharing_epoch.load(Ordering::Acquire)
    }

    pub(super) fn sharing_restricted(&self) {
        let mut readers = self.readers.lock().expect("forum catalog lock");
        self.sharing_epoch.fetch_add(1, Ordering::AcqRel);
        readers.waiting.clear();
    }

    pub(super) fn clear_expected_authors(&self) {
        self.readers
            .lock()
            .expect("forum catalog lock")
            .expected_authors
            .clear();
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub(super) fn register_reader(&self, device: &str, generation: u64, sharing_epoch: u64) {
        let mut state = self.readers.lock().expect("forum catalog lock");
        if self.sharing_epoch() != sharing_epoch {
            return;
        }
        state.waiting.retain(|(other, _)| other != device);
        if state.waiting.len() == MAX_PEERS {
            state.waiting.pop_front();
        }
        state.waiting.push_back((device.to_owned(), generation));
        if self.generation() != generation {
            self.changed.notify_one();
        }
    }

    pub(super) fn listening(&self) -> bool {
        self.hints.receiver_count() != 0
    }

    pub(super) fn expect_author(&self, device: &str) {
        let mut state = self.readers.lock().expect("forum catalog lock");
        state.expected_authors.retain(|other| other != device);
        if state.expected_authors.len() == MAX_PEERS {
            state.expected_authors.pop_front();
        }
        state.expected_authors.push_back(device.to_owned());
    }

    fn take_due(&self) -> (u64, Vec<String>) {
        let mut state = self.readers.lock().expect("forum catalog lock");
        let generation = self.generation();
        let mut due = Vec::new();
        state.waiting.retain(|(device, observed)| {
            if *observed == generation {
                true
            } else {
                due.push(device.clone());
                false
            }
        });
        (self.sharing_epoch(), due)
    }
}

impl Node {
    pub fn subscribe_forum_catalog_changes(&self) -> broadcast::Receiver<String> {
        self.forum_catalog.hints.subscribe()
    }

    pub(super) fn note_forum_catalog_change(&self) {
        self.forum_catalog.generation.fetch_add(1, Ordering::AcqRel);
        if !self
            .forum_catalog
            .readers
            .lock()
            .expect("forum catalog lock")
            .waiting
            .is_empty()
        {
            self.forum_catalog.changed.notify_one();
        }
    }

    pub(super) fn receive_forum_catalog_hint(&self, channel: &SecureChannel<TcpStream>) {
        let catalog = &self.forum_catalog;
        if !catalog.listening()
            || !ForumLink::new(self, channel, false).is_ok_and(|link| link.authorized(self, false))
        {
            return;
        }
        let device = channel.peer_identity().user_id();
        let mut state = catalog.readers.lock().expect("forum catalog lock");
        if let Some(index) = state.expected_authors.iter().position(|id| id == &device) {
            state.expected_authors.remove(index);
            let _ = catalog.hints.send(device);
        }
    }

    pub(super) async fn run_forum_catalog_notifications(&self) {
        loop {
            self.forum_catalog.changed.notified().await;
            let (epoch, devices) = self.forum_catalog.take_due();
            let Some(lease) = self.feature_lease(super::OptionalFeature::Forum) else {
                continue;
            };
            super::feature_registry::serve(lease, async {
                for device in devices {
                    if self.runtime_work.is_closed() {
                        return;
                    }
                    if !self.feature_enabled(super::OptionalFeature::Forum)
                        || self.forum_catalog.sharing_epoch() != epoch
                    {
                        break;
                    }
                    // One outbound socket at a time. Socket admission and every
                    // application-frame commit recheck scope, privacy and authority.
                    let _ = tokio::time::timeout(Duration::from_secs(3), async {
                        let (link, mut channel) = self.forum_open(&device, true).await?;
                        if !self.feature_enabled(super::OptionalFeature::Forum)
                            || self.forum_catalog.sharing_epoch() != epoch
                        {
                            return Ok(());
                        }
                        link.send(
                            self,
                            &mut channel,
                            mesh_talk_protocol::forum::INDEX_CHANGED,
                            true,
                        )
                        .await
                    })
                    .await;
                }
            })
            .await;
            if self.runtime_work.is_closed() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selective_scan_churn_evicts_without_growing_or_losing_recent_progress() {
        let catalog = ForumCatalog::default();
        let key = |i: usize| {
            let mut device = [0u8; 32];
            device[..8].copy_from_slice(&(i as u64).to_le_bytes());
            (device, [9; 32])
        };
        let capacity = || catalog.relay_scans.lock().unwrap().capacity();
        assert_eq!(capacity(), 0);
        for i in 0..MAX_SCAN_POSITIONS {
            catalog.advance_relay(key(i), RelayScan::default());
        }
        let slots = capacity();
        for i in MAX_SCAN_POSITIONS..(3 * MAX_SCAN_POSITIONS) {
            catalog.advance_relay(
                key(0),
                RelayScan {
                    epoch: i as u64,
                    ..Default::default()
                },
            );
            catalog.advance_relay(key(i), RelayScan::default());
        }
        assert_eq!(
            catalog.relay_scans.lock().unwrap().len(),
            MAX_SCAN_POSITIONS
        );
        assert!(catalog.relay_scan(key(1)).is_none());
        assert_eq!(
            catalog.relay_scan(key(0)).unwrap().epoch,
            (3 * MAX_SCAN_POSITIONS - 1) as u64
        );
        assert_eq!(capacity(), slots);
        let bytes = slots * size_of::<(StreamPeer, RelayScan)>();
        println!("forum_r5 phase=positions slots={slots} capacity_bytes={bytes}");
    }
}
