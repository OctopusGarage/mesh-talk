//! One short-lived bulk upload budget per desktop node. Only file producers
//! opt in, before rechecking their source and taking any frame admission gate.
use std::time::Duration;
use tokio::{
    sync::{Mutex, watch},
    time::{Instant, sleep_until, timeout_at},
};

const LEASE: Duration = Duration::from_secs(10);
const DEFAULT_KIB: u32 = 192;

#[derive(Clone, Copy)]
struct Limit {
    since: Instant,
    end: Instant,
    kib: u32,
}
const MAX_WAIT: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct BulkUpload {
    pressure: watch::Sender<Option<Limit>>,
    last: Mutex<Option<(Instant, usize)>>,
}

impl BulkUpload {
    pub(crate) fn report(&self, congested: bool) {
        self.set_limit(congested.then_some(DEFAULT_KIB));
    }

    pub(crate) fn set_limit(&self, kib: Option<u32>) {
        let now = Instant::now();
        self.pressure.send_modify(|current| {
            *current = kib.map(|rate| Limit {
                since: current
                    .filter(|old| old.end > now)
                    .map_or(now, |old| old.since),
                end: now + LEASE,
                kib: rate.clamp(48, 512),
            });
        });
    }

    pub(crate) fn active(&self) -> bool {
        self.pressure
            .borrow()
            .is_some_and(|limit| limit.end > Instant::now())
    }

    /// Queue only existing producers. Charge on dispatch, so cancellation
    /// reserves nothing. A new rate also re-prices the current wait.
    pub(crate) async fn pace(&self, bytes: usize) {
        if !self.active() {
            return;
        }
        let deadline = Instant::now() + MAX_WAIT;
        let mut changes = self.pressure.subscribe();
        let Ok(mut last) = timeout_at(deadline, self.last.lock()).await else {
            return;
        };
        loop {
            let Some(limit) = *changes.borrow_and_update() else {
                return;
            };
            let now = Instant::now();
            if now >= limit.end {
                return;
            }
            let due = match *last {
                Some((sent, size)) if sent >= limit.since => {
                    sent + Duration::from_secs_f64(size as f64 / (f64::from(limit.kib) * 1024.0))
                }
                _ => now,
            };
            if now >= due || now >= deadline {
                *last = Some((now, bytes));
                return;
            }
            tokio::select! {
                _ = sleep_until(due.min(limit.end).min(deadline)) => {},
                _ = changes.changed() => {},
            }
        }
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
    use tokio::time::{advance, sleep, timeout};

    #[tokio::test(start_paused = true)]
    async fn live_rate_changes_reprice_waiters_and_clamp_invalid_budgets() {
        let budget = BulkUpload::default();
        let start = Instant::now();
        budget.set_limit(Some(0));
        budget.pace(CHUNK_SIZE).await;
        let improve = async {
            sleep(Duration::from_millis(100)).await;
            budget.set_limit(Some(384));
        };
        tokio::join!(budget.pace(CHUNK_SIZE), improve);
        assert_eq!(start.elapsed(), Duration::from_millis(125));
        budget.set_limit(Some(1));
        budget.pace(CHUNK_SIZE).await;
        assert_eq!(start.elapsed(), Duration::from_millis(1125));
        budget.set_limit(Some(u32::MAX));
        budget.pace(CHUNK_SIZE).await;
        assert_eq!(start.elapsed(), Duration::from_millis(1219));
        budget.set_limit(None);
        budget.pace(CHUNK_SIZE).await;
        assert!(!budget.active());
    }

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

    // Replay actual dispatch times through a FIFO with background sync.
    // The impaired link adds deterministic jitter to each page ACK and
    // retransmits one lost file frame every five pages.
    // These are synthetic queue delays, not end-to-end media measurements.
    async fn replay(rate: Option<u32>, file_first: bool, mbps: u64, impaired: bool) -> [u64; 2] {
        let budget = BulkUpload::default();
        let start = Instant::now();
        let audio_start = if file_first { 2000 } else { 0 };
        let mut queue = Vec::new();
        if !file_first {
            advance(Duration::from_secs(2)).await;
        }
        let wire = Duration::from_micros(CHUNK_SIZE as u64 * 8 / mbps);
        for page in 0..20 {
            if start.elapsed().as_millis() >= audio_start {
                budget.set_limit(rate);
            }
            let mut end = Duration::ZERO;
            for _ in 0..8 {
                budget.pace(CHUNK_SIZE).await;
                let sent = start.elapsed();
                queue.push((sent.as_micros(), CHUNK_SIZE, 2));
                end = end.max(sent) + wire;
            }
            if impaired && page % 5 == 3 {
                end += Duration::from_millis(50);
                queue.push((end.as_micros(), CHUNK_SIZE, 2));
                end += wire;
            }
            let ack = if impaired {
                [25, 90, 50, 130][page % 4]
            } else {
                50
            };
            sleep_until(start + end + Duration::from_millis(ack)).await;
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
            free = free.max(at) + bytes as u128 * 8 / u128::from(mbps);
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
        for (mbps, rate, impaired) in [
            (4, 192, false),
            (1, 48, true),
            (2, 96, true),
            (8, 384, true),
        ] {
            for file_first in [false, true] {
                let before = replay(None, file_first, mbps, impaired).await;
                let after = replay(Some(rate), file_first, mbps, impaired).await;
                eprintln!(
                    "{mbps} Mbps, file_first={file_first}, audio/chat p95 ms {before:?} -> {after:?}"
                );
                for (raw, protected) in before.into_iter().zip(after) {
                    assert!(protected * mbps <= 440 && protected * 4 < raw);
                }
            }
        }
    }
}
