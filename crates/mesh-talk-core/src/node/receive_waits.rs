//! Volatile scheduling hints for immutable, already examined receive work.
//! The caller owns every binding, invalidation and authorization decision.

use crate::eventlog::{ConversationId, EventId};
use std::{collections::BTreeMap, time::Duration};
use tokio::time::Instant;

// Match the receive selector. A full page must not churn on a cyclic scan
// of capacity + 1 items. Overflow continues through normal admission.
pub(super) const SCOPES: usize = 8;
pub(super) const IDS: usize = 128;
pub(super) const RECHECK: Duration = Duration::from_secs(30 * 60);

struct Page<B, T> {
    conversation: ConversationId,
    binding: B,
    until: Instant,
    entries: BTreeMap<EventId, T>,
}

pub(super) struct ReceiveWaits<B, T>(Vec<Page<B, T>>);

impl<B: PartialEq, T> ReceiveWaits<B, T> {
    pub(super) fn new() -> Self {
        Self(Vec::new())
    }

    pub(super) fn remember(
        &mut self,
        conversation: ConversationId,
        id: EventId,
        binding: B,
        target: T,
    ) {
        let now = Instant::now();
        self.0.retain(|page| {
            now < page.until && (page.conversation != conversation || page.binding == binding)
        });
        let page = if let Some(i) = self.0.iter().position(|p| p.conversation == conversation) {
            &mut self.0[i]
        } else {
            if self.0.len() == SCOPES {
                return;
            }
            self.0.push(Page {
                conversation,
                binding,
                until: now + RECHECK,
                entries: BTreeMap::new(),
            });
            self.0.last_mut().expect("just inserted")
        };
        if page.entries.len() < IDS {
            page.entries.entry(id).or_insert(target);
        }
    }

    pub(super) fn binding(&self, conversation: ConversationId, id: EventId) -> Option<&B> {
        self.0
            .iter()
            .find(|p| {
                p.conversation == conversation
                    && Instant::now() < p.until
                    && p.entries.contains_key(&id)
            })
            .map(|p| &p.binding)
    }

    pub(super) fn retain_bindings(&mut self, mut keep: impl FnMut(&B) -> bool) {
        self.0.retain(|p| keep(&p.binding));
    }

    pub(super) fn retain_targets(&mut self, mut keep: impl FnMut(&T) -> bool) {
        self.0.retain_mut(|p| {
            p.entries.retain(|_, target| keep(target));
            !p.entries.is_empty()
        });
    }

    // Resolve a changed author once, before taking any body from this page.
    pub(super) fn refresh(
        &mut self,
        conversation: ConversationId,
        current: impl FnOnce(&B) -> bool,
        mut keep: impl FnMut(&T) -> bool,
    ) {
        let Some(i) = self.0.iter().position(|p| p.conversation == conversation) else {
            return;
        };
        let page = &mut self.0[i];
        if Instant::now() >= page.until || !current(&page.binding) {
            self.0.swap_remove(i);
            return;
        }
        page.entries.retain(|_, target| keep(target));
        if page.entries.is_empty() {
            self.0.swap_remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn cyclic_overflow_rechecks_only_excess_work_and_reclaims_expired_pages() {
        let mut waits = ReceiveWaits::new();
        let conv = |i| ConversationId::new([i as u8; 32]);
        let id = |i| EventId::new([i as u8; 32]);
        for turn in 0..3 {
            let mut misses = 0;
            for c in 0..=SCOPES {
                for n in 0..=IDS {
                    if waits.binding(conv(c), id(n)).is_none() {
                        misses += 1;
                        waits.remember(conv(c), id(n), c, n);
                    }
                }
            }
            let total = (SCOPES + 1) * (IDS + 1);
            assert_eq!(
                misses,
                if turn == 0 {
                    total
                } else {
                    total - SCOPES * IDS
                }
            );
        }
        tokio::time::advance(RECHECK).await;
        waits.remember(conv(SCOPES), id(IDS), 0, 0);
        assert_eq!(waits.binding(conv(SCOPES), id(IDS)), Some(&0));
        assert!(waits.binding(conv(0), id(0)).is_none());
    }
}
