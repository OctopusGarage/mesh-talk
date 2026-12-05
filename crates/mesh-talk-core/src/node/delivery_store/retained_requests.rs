//! Retained idempotency bindings and their derived time index.
use super::*;

pub const REQUEST_RETRY_WINDOW_DAYS: u64 = 7;
pub(super) const REQUEST_RETRY_WINDOW_MS: u64 = REQUEST_RETRY_WINDOW_DAYS * 24 * 60 * 60 * 1000;
const REQUEST_CAPACITY: usize = 100_000;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RequestRecord {
    pub request_id: [u8; 32],
    pub digest: [u8; 32],
    pub destination: crate::node::MessageDestination,
    pub message_id: EventId,
    pub accepted_at_ms: u64,
}

impl RequestRecord {
    pub(super) fn live_at(&self, now: u64) -> bool {
        now.saturating_sub(self.accepted_at_ms) < REQUEST_RETRY_WINDOW_MS
    }
}

#[derive(Default)]
pub(super) struct RetainedRequests {
    records: BTreeMap<[u8; 32], RequestRecord>,
    times: BTreeSet<(u64, [u8; 32])>,
}

impl RetainedRequests {
    pub(super) fn capacity_exhausted(&self, now: u64, pending: usize) -> bool {
        let total = self.records.len() + pending;
        if total < REQUEST_CAPACITY {
            return false;
        }
        // Only enough expired entries to admit one more request need be examined.
        let needed = total - REQUEST_CAPACITY + 1;
        self.times
            .iter()
            .take(needed)
            .take_while(|(at, _)| now.saturating_sub(*at) >= REQUEST_RETRY_WINDOW_MS)
            .count()
            < needed
    }

    pub(super) fn record(&self, id: &[u8; 32]) -> Option<&RequestRecord> {
        self.records.get(id)
    }

    pub(super) fn installed(&self, incoming: &RequestRecord) -> Result<bool, LogError> {
        match self
            .record(&incoming.request_id)
            .filter(|existing| existing.live_at(incoming.accepted_at_ms))
        {
            Some(existing) if existing != incoming => Err(invalid("conflicting request metadata")),
            existing => Ok(existing.is_some()),
        }
    }

    pub(super) fn install(&mut self, request: RequestRecord) {
        while let Some(&(at, id)) = self.times.first() {
            if request.accepted_at_ms.saturating_sub(at) < REQUEST_RETRY_WINDOW_MS {
                break;
            }
            self.times.pop_first();
            self.records.remove(&id);
        }
        if let Some(old) = self.records.get(&request.request_id) {
            self.times.remove(&(old.accepted_at_ms, old.request_id));
        }
        self.times
            .insert((request.accepted_at_ms, request.request_id));
        self.records.insert(request.request_id, request);
    }

    pub(super) fn snapshot(&self) -> impl ExactSizeIterator<Item = RequestRecord> + '_ {
        self.records.values().cloned()
    }
}
