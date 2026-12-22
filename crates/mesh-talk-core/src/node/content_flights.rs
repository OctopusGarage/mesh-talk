//! Per-node hints for signed downloads. A reader only learns to check its
//! own repository again. No bytes, permits or access decisions are shared.
use crate::eventlog::event::{Author, ConversationId};
use std::{collections::HashMap, sync::Mutex};
use tokio::sync::watch;

type Key = (ConversationId, Author, u32);
const MAX: usize = 256;

#[derive(Default)]
pub(super) struct Downloads(Mutex<HashMap<Key, Option<watch::Sender<()>>>>);

pub(super) struct Flight<'a>(&'a Downloads, Key);

impl Downloads {
    pub fn track(&self, file: ConversationId, author: Author, index: u32) -> Option<Flight<'_>> {
        let mut active = self.0.lock().expect("download tracking");
        let key = (file, author, index);
        if active.len() >= MAX || active.contains_key(&key) {
            return None;
        }
        active.insert(key, None);
        Some(Flight(self, key))
    }

    pub fn observe(
        &self,
        file: ConversationId,
        author: Author,
        index: u32,
    ) -> Option<watch::Receiver<()>> {
        let mut active = self.0.lock().expect("download tracking");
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
        let signal = self.0.0.lock().expect("download tracking").remove(&self.1);
        // Wake readers outside the map lock on both completion and cancellation.
        drop(signal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
