//! One short-lived bulk upload budget per desktop node. Only file producers
//! opt in, before rechecking their source and taking any frame admission gate.
use std::time::Duration;
use tokio::{
    sync::{Mutex, watch},
    time::{Instant, sleep_until, timeout},
};

const LEASE: Duration = Duration::from_secs(10);
const BYTES_PER_SECOND: usize = 192 * 1024;
const MAX_WAIT: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct BulkUpload {
    pressure: watch::Sender<Option<Instant>>,
    next: Mutex<Option<Instant>>,
}

impl BulkUpload {
    pub(crate) fn report(&self, congested: bool) {
        self.pressure
            .send_replace(congested.then(|| Instant::now() + LEASE));
    }

    pub(crate) fn active(&self) -> bool {
        self.pressure
            .borrow()
            .is_some_and(|end| end > Instant::now())
    }

    /// The mutex queues only existing producers, never bytes or spawned work.
    /// Charge at dispatch so cancelling a waiter reserves no future bandwidth.
    /// Bound admission delay even with more streams than the normal file window.
    pub(crate) async fn pace(&self, bytes: usize) {
        if !self.active() {
            return;
        }
        let mut changes = self.pressure.subscribe();
        let _ = timeout(MAX_WAIT, async {
            let mut next = self.next.lock().await;
            loop {
                let Some(end) = *changes.borrow_and_update() else {
                    return;
                };
                let now = Instant::now();
                if now >= end {
                    return;
                }
                let due = next.unwrap_or(now);
                if due <= now {
                    *next =
                        Some(now + Duration::from_secs_f64(bytes as f64 / BYTES_PER_SECOND as f64));
                    return;
                }
                tokio::select! {
                    _ = sleep_until(due.min(end)) => {},
                    _ = changes.changed() => {},
                }
            }
        })
        .await;
    }
}

impl<S> super::SecureChannel<S> {
    pub(crate) async fn pace_upload(&mut self, bytes: usize) {
        if let Some(budget) = &self.bulk_upload {
            budget.pace(bytes).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::CHUNK_SIZE;
    use tokio::time::{advance, sleep};

    #[tokio::test(start_paused = true)]
    async fn one_budget_for_competing_senders_and_no_debt_after_hangup() {
        let budget = BulkUpload::default();
        budget.report(true);
        let start = Instant::now();
        tokio::join!(
            budget.pace(CHUNK_SIZE),
            budget.pace(CHUNK_SIZE),
            budget.pace(CHUNK_SIZE)
        );
        assert_eq!(start.elapsed(), Duration::from_millis(500));
        let release = async {
            sleep(Duration::from_millis(10)).await;
            budget.report(false);
        };
        tokio::join!(budget.pace(CHUNK_SIZE), budget.pace(CHUNK_SIZE), release);
        for _ in 0..100 {
            budget.pace(CHUNK_SIZE).await;
        }
        assert_eq!(start.elapsed(), Duration::from_millis(510));
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_renewal_and_lost_release_are_bounded() {
        let budget = BulkUpload::default();
        budget.report(true);
        advance(LEASE - Duration::from_millis(50)).await;
        budget.report(true);
        budget.pace(CHUNK_SIZE).await;
        let start = Instant::now();
        assert!(
            timeout(Duration::from_millis(100), budget.pace(CHUNK_SIZE))
                .await
                .is_err()
        );
        budget.pace(CHUNK_SIZE).await;
        assert_eq!(start.elapsed(), Duration::from_millis(250));
        advance(LEASE - Duration::from_millis(300)).await;
        budget.pace(CHUNK_SIZE).await;
        budget.pace(CHUNK_SIZE).await;
        assert_eq!(start.elapsed(), LEASE);
        assert!(!budget.active());
    }

    // Replay actual dispatch times through a 4 Mbit/s FIFO. A page ACK
    // returns 50 ms after serialization. Background sync shares the queue.
    // These are synthetic queue delays, not end-to-end media measurements.
    async fn replay(protect: bool, file_first: bool) -> [u64; 2] {
        let budget = BulkUpload::default();
        let start = Instant::now();
        let audio_start = if file_first { 2000 } else { 0 };
        let mut queue = Vec::new();
        if !file_first {
            advance(Duration::from_secs(2)).await;
        }
        for _ in 0..20 {
            if protect && start.elapsed().as_millis() >= audio_start {
                budget.report(true);
            }
            let mut end = Duration::ZERO;
            for _ in 0..8 {
                budget.pace(CHUNK_SIZE).await;
                let sent = start.elapsed();
                queue.push((sent.as_micros(), CHUNK_SIZE, 2));
                end = end.max(sent) + Duration::from_micros(CHUNK_SIZE as u64 * 2);
            }
            sleep_until(start + end + Duration::from_millis(50)).await;
        }
        let duration = start.elapsed().as_millis();
        for (kind, interval, bytes) in [(0, 20, 160), (1, 233, 512), (2, 1000, 1024)] {
            for at in (audio_start..duration).step_by(interval) {
                queue.push((at * 1000, bytes, kind));
            }
        }
        queue.sort_unstable();
        let mut free = 0;
        let mut delays = [vec![], vec![]];
        for (at, bytes, kind) in queue {
            free = free.max(at) + bytes as u128 * 2;
            if kind < 2 {
                delays[kind].push(((free - at) / 1000) as u64);
            }
        }
        delays.map(|mut samples| {
            samples.sort_unstable();
            samples[(samples.len() * 95).div_ceil(100) - 1]
        })
    }

    #[tokio::test(start_paused = true)]
    async fn reduces_audio_and_chat_queue_delay_in_both_start_orders() {
        for file_first in [false, true] {
            let before = replay(false, file_first).await;
            let after = replay(true, file_first).await;
            eprintln!("file_first={file_first}, audio/chat p95 ms {before:?} -> {after:?}");
            for (raw, protected) in before.into_iter().zip(after) {
                assert!(protected <= 110 && protected * 4 < raw);
            }
        }
    }
}
