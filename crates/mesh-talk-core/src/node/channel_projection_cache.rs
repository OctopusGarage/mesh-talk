//! Bounded, principal-scoped metadata only. Event payloads never enter this cache.
use super::privacy_sync::{HistorySyncStamp, SelectionStamp};
use crate::{
    eventlog::{ConversationId, sync::network::SyncMetadata},
    identity::device::PublicIdentity,
};
use std::collections::VecDeque;

const MAX_PROJECTIONS: usize = 128;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ProjectionKey {
    pub conversation: ConversationId,
    pub raw: ([u8; 32], usize),
    pub peer: PublicIdentity,
    pub own: PublicIdentity,
    pub own_account: String,
    pub established: Option<[u8; 32]>,
    pub privacy_generation: u64,
    pub privacy_configured: bool,
    pub inbound: bool,
    pub sharing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProjectionMetadata {
    pub fingerprint: [u8; 32],
    pub len: usize,
    pub requires_v2: bool,
    pub requires_v3: bool,
    pub requires_v4: bool,
    pub requires_v5: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct PullComparisonScope {
    pub peer: PublicIdentity,
    pub own: PublicIdentity,
    pub own_account: String,
    pub conversation: ConversationId,
}

#[derive(PartialEq, Eq)]
pub(super) struct PagedProjectionScope {
    pub principal: PullComparisonScope,
    pub inbound: bool,
    pub pull_only: bool,
}

enum Entry {
    Legacy(Box<ProjectionKey>, ProjectionMetadata),
    Paged(
        Option<Box<PagedProjectionScope>>,
        SelectionStamp,
        SyncMetadata,
    ),
    // This variant is exclusively ordinary outbound, non-denied pull-only work.
    PullQuiet(
        Box<PullComparisonScope>,
        HistorySyncStamp,
        crate::eventlog::sync::network::QuietComparison,
        tokio::time::Instant,
    ),
}

#[derive(Default)]
pub(super) struct ChannelProjectionCache {
    entries: VecDeque<Entry>,
}

impl ChannelProjectionCache {
    pub fn get(&self, key: &ProjectionKey) -> Option<ProjectionMetadata> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::Legacy(stored, value) if stored.as_ref() == key => Some(*value),
            _ => None,
        })
    }

    pub fn insert(&mut self, key: ProjectionKey, value: ProjectionMetadata) {
        // Replace an older revision for the same principal/conversation rather
        // than letting one active conversation consume the entire bound.
        self.entries.retain(|entry| match entry {
            Entry::Legacy(old, _) => {
                old.conversation != key.conversation
                    || old.peer != key.peer
                    || old.own != key.own
                    || old.inbound != key.inbound
            }
            Entry::Paged(..) | Entry::PullQuiet(..) => true,
        });
        if self.entries.len() == MAX_PROJECTIONS {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry::Legacy(Box::new(key), value));
    }

    pub fn get_paged(&self, stamp: &HistorySyncStamp) -> Option<SyncMetadata> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::Paged(_, stored, value) if &stored.exact == stamp => Some(*value),
            _ => None,
        })
    }

    /// Admission keeps at most one revision per scope. The caller must release
    /// the cache lock and match the complete live stamp before using the answer.
    pub fn paged_candidate(
        &self,
        scope: &PagedProjectionScope,
    ) -> Option<(SelectionStamp, SyncMetadata)> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::Paged(Some(key), stamp, value) if key.as_ref() == scope => {
                Some((stamp.clone(), *value))
            }
            _ => None,
        })
    }

    /// Advance only the exact candidate observed before checking live authority.
    /// A late probe cannot resurrect an eviction or overwrite newer metadata.
    pub fn refresh_paged(
        &mut self,
        scope: &PagedProjectionScope,
        previous: &SelectionStamp,
        current: SelectionStamp,
    ) {
        for entry in &mut self.entries {
            if let Entry::Paged(Some(key), stored, _) = entry
                && key.as_ref() == scope
                && stored == previous
            {
                *stored = current;
                return;
            }
        }
    }

    /// Return whether admission evicted another bounded metadata entry.
    pub fn insert_paged(
        &mut self,
        scope: Option<PagedProjectionScope>,
        stamp: impl Into<SelectionStamp>,
        value: SyncMetadata,
    ) -> bool {
        let stamp = stamp.into();
        if value.fingerprint.is_none() || self.get_paged(&stamp.exact).is_some() {
            return false;
        }
        if let Some(scope) = &scope {
            self.entries.retain(
                |entry| !matches!(entry, Entry::Paged(Some(old), ..) if old.as_ref() == scope),
            );
        }
        let evicted = self.entries.len() == MAX_PROJECTIONS;
        if evicted {
            self.entries.pop_front();
        }
        self.entries
            .push_back(Entry::Paged(scope.map(Box::new), stamp, value));
        evicted
    }

    pub fn pull_comparison(
        &self,
        scope: &PullComparisonScope,
        stamp: &HistorySyncStamp,
    ) -> Option<crate::eventlog::sync::network::QuietComparison> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::PullQuiet(key, local, hint, expires)
                if key.as_ref() == scope
                    && local == stamp
                    && tokio::time::Instant::now() < *expires =>
            {
                Some(*hint)
            }
            _ => None,
        })
    }
    pub fn insert_pull_comparison(
        &mut self,
        scope: PullComparisonScope,
        stamp: HistorySyncStamp,
        hint: crate::eventlog::sync::network::QuietComparison,
    ) {
        // A hit never renews an earned deadline, even if another full query
        // observes the same unchanged pair while the hint is live.
        if self.pull_comparison(&scope, &stamp) == Some(hint) {
            return;
        }
        self.entries
            .retain(|entry| !matches!(entry, Entry::PullQuiet(key, ..) if key.as_ref() == &scope));
        if self.entries.len() == MAX_PROJECTIONS {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry::PullQuiet(
            Box::new(scope),
            stamp,
            hint,
            tokio::time::Instant::now() + std::time::Duration::from_secs(300),
        ));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}
