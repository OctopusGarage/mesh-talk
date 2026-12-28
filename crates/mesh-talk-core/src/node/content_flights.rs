//! Durable downloads signal a repository recheck. Overlapping preview reads
//! may share signed ciphertext but never plaintext, grants or permits.
use crate::eventlog::event::{Author, ConversationId, Event, EventId};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{OnceCell, watch};

type Key = (ConversationId, Author, u32);
const MAX: usize = 256;

#[derive(Default)]
pub(super) struct Downloads {
    durable: Mutex<HashMap<Key, Option<watch::Sender<()>>>>,
    playback: Mutex<HashMap<PlaybackKey, Weak<Reply>>>,
}
// Only concurrent requests for the same signed ciphertext from the same
// provider can share I/O. Never retain an answer after the last waiter leaves.
type PlaybackKey = (Key, EventId, [u8; 32]);
type Reply = OnceCell<Result<Option<Event>, ()>>;
const MAX_PLAYBACK: usize = 16;

impl Downloads {
    pub fn playback(
        &self,
        file: ConversationId,
        offer: EventId,
        author: Author,
        index: u32,
        source: [u8; 32],
    ) -> Option<Arc<Reply>> {
        let mut reads = self.playback.lock().expect("playback requests");
        reads.retain(|_, cell| cell.strong_count() > 0);
        let key = ((file, author, index), offer, source);
        if let Some(active) = reads.get(&key).and_then(Weak::upgrade) {
            return Some(active);
        }
        if reads.len() >= MAX_PLAYBACK {
            return None;
        }
        // Cancellation drops the initializing future and releases the cell
        // for another waiter. No mutex is held during a dial or read.
        let cell = Arc::new(OnceCell::new());
        reads.insert(key, Arc::downgrade(&cell));
        Some(cell)
    }
}

pub(super) struct Flight<'a>(&'a Downloads, Key);

impl Downloads {
    pub fn track(&self, file: ConversationId, author: Author, index: u32) -> Option<Flight<'_>> {
        let mut active = self.durable.lock().expect("download tracking");
        let key = (file, author, index);
        if active.len() >= MAX {
            return None;
        }
        match active.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(None);
                Some(Flight(self, key))
            }
            Entry::Occupied(_) => None,
        }
    }

    pub fn observe(
        &self,
        file: ConversationId,
        author: Author,
        index: u32,
    ) -> Option<watch::Receiver<()>> {
        let mut active = self.durable.lock().expect("download tracking");
        let signal = active.get_mut(&(file, author, index))?;
        Some(
            signal
                .get_or_insert_with(|| watch::channel(()).0)
                .subscribe(),
        )
    }
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        let signal = self
            .0
            .durable
            .lock()
            .expect("download tracking")
            .remove(&self.1);
        // Wake readers outside the map lock on both completion and cancellation.
        drop(signal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn playback_is_source_scoped_bounded_and_cancel_safe() {
        let jobs = Downloads::default();
        let file = ConversationId::new([1; 32]);
        let author = Author::from_ed25519([2; 32]);
        let read = |offer, source, index| {
            jobs.playback(file, EventId::new([offer; 32]), author, index, [source; 32])
        };
        let first = read(3, 4, 0).unwrap();
        let other = read(3, 4, 0).unwrap();
        assert!(Arc::ptr_eq(&first, &other));
        for isolated in [read(5, 4, 0), read(3, 5, 0), read(3, 4, 1)] {
            assert!(!Arc::ptr_eq(&first, &isolated.unwrap()));
        }
        {
            let init = first.get_or_init(std::future::pending);
            tokio::pin!(init);
            tokio::select! { biased;
                _ = &mut init => unreachable!(),
                _ = std::future::ready(()) => {}
            }
        }
        assert!(matches!(
            other.get_or_init(|| async { Ok(None) }).await,
            Ok(None)
        ));
        drop(first);
        drop(other);
        let held: Vec<_> = (0..MAX_PLAYBACK)
            .map(|i| read(3, 4, i as u32).unwrap())
            .collect();
        assert!(held[0].get().is_none());
        assert!(read(3, 4, 99).is_none());
        assert!(Arc::ptr_eq(&held[0], &read(3, 4, 0).unwrap()));
        drop(held);
        assert!(read(3, 4, 99).is_some());
    }

    #[tokio::test]
    async fn cancellation_releases_only_its_own_readers() {
        let jobs = Downloads::default();
        let file = ConversationId::new([1; 32]);
        let author = Author::from_ed25519([2; 32]);
        let job = jobs.track(file, author, 1).unwrap();
        assert!(jobs.track(file, author, 1).is_none());
        assert!(jobs.observe(file, author, 2).is_none());
        assert!(
            jobs.observe(file, Author::from_ed25519([3; 32]), 1)
                .is_none()
        );
        let mut first = jobs.observe(file, author, 1).unwrap();
        drop(jobs.observe(file, author, 1));
        assert!(!first.has_changed().unwrap());
        drop(job);
        let replacement = jobs.track(file, author, 1).unwrap();
        assert!(first.changed().await.is_err());
        assert!(
            !jobs
                .observe(file, author, 1)
                .unwrap()
                .has_changed()
                .unwrap()
        );
        drop(replacement);
        assert!(jobs.observe(file, author, 1).is_none());
    }

    #[test]
    fn full_table_rejects_new_keys_but_keeps_existing_flights_unique() {
        let jobs = Downloads::default();
        let author = Author::from_ed25519([2; 32]);
        let mut flights = Vec::new();
        for index in 0..MAX as u32 {
            flights.push(
                jobs.track(ConversationId::new([index as u8; 32]), author, index)
                    .unwrap(),
            );
        }
        assert!(
            jobs.track(ConversationId::new([255; 32]), author, u32::MAX)
                .is_none()
        );
        assert!(
            jobs.track(ConversationId::new([0; 32]), author, 0)
                .is_none()
        );
        drop(flights.pop());
        assert!(
            jobs.track(ConversationId::new([255; 32]), author, u32::MAX)
                .is_some()
        );
    }
}
