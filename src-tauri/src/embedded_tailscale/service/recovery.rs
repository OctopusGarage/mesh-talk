//! The sole command owner also watches the child. There is no independent
//! respawn task that could outlive the runtime or race an explicit stop.
use super::{Action, Network, Service};
use crate::embedded_tailscale::Request;
use std::time::Duration;
use tokio::{sync::mpsc, time::Instant};

#[derive(Default)]
struct Recovery {
    probes: u8,
    restarts: u8,
    attached_since: Option<Instant>,
    deadline: Option<Instant>,
}

impl Recovery {
    fn schedule(&mut self, pending: bool, attached: bool, missing: bool) -> Option<Instant> {
        if attached {
            self.attached_since.get_or_insert_with(Instant::now);
        } else if let Some(start) = self.attached_since.take() {
            if start.elapsed() >= Duration::from_secs(60) {
                self.restarts = 0;
            }
            self.deadline = None;
        }
        if !pending {
            self.deadline = None;
            return None;
        }
        let (attempt, limit) = if missing {
            (self.restarts, 5)
        } else {
            (self.probes, 20)
        };
        if attempt >= limit {
            return None;
        }
        // Status reads cannot postpone a retry or consume a restart slot.
        Some(
            *self.deadline.get_or_insert_with(|| {
                Instant::now() + Duration::from_millis(250 << attempt.min(4))
            }),
        )
    }

    fn advance(&mut self, missing: bool) {
        self.deadline = None;
        if missing {
            self.restarts += 1;
            self.probes = 0;
        } else {
            self.probes += 1;
        }
    }
}

impl Service {
    async fn exited(&mut self) {
        match &mut self.network {
            Some(Network::Starting(child)) => child.wait_for_exit().await,
            Some(Network::Attached(manager)) => manager.closed().await,
            None => std::future::pending().await,
        }
    }

    pub(crate) async fn run(&mut self, queue: &mut mpsc::Receiver<Request>) {
        let mut recovery = Recovery::default();
        self.recover().await;
        loop {
            let missing = self.network.is_none();
            let due = recovery.schedule(
                self.pending,
                matches!(self.network, Some(Network::Attached(_))),
                missing,
            );
            tokio::select! {
                request = queue.recv() => {
                    let Some(Request { action, revision, reply }) = request else { break };
                    if reply.is_closed() {
                        continue;
                    }
                    let explicit = matches!(action, Action::Login | Action::Connect);
                    let view = self.apply(action, revision).await;
                    if explicit && view.is_ok() {
                        recovery = Recovery::default();
                    }
                    let _ = reply.send(view);
                }
                _ = self.exited() => {
                    // Drop the old route table before a new helper can claim the profile.
                    self.network = None;
                    self.pending = true;
                    recovery.deadline = None;
                }
                _ = async { tokio::time::sleep_until(due.expect("scheduled")).await }, if due.is_some() => {
                    recovery.advance(missing);
                    self.recover().await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn crash_loop_is_bounded_even_when_the_helper_briefly_reports_running() {
        let mut retry = Recovery::default();
        for ms in [250, 500, 1000, 2000, 4000] {
            assert_eq!(retry.schedule(false, true, false), None);
            let due = retry.schedule(true, false, true).unwrap();
            assert_eq!(due - Instant::now(), Duration::from_millis(ms));
            tokio::time::advance(Duration::from_millis(100)).await;
            assert_eq!(retry.schedule(true, false, true), Some(due));
            tokio::time::sleep_until(due).await;
            retry.advance(true);
        }
        assert_eq!(retry.schedule(true, false, true), None);
        assert_eq!(retry.schedule(false, true, false), None);
        tokio::time::advance(Duration::from_secs(60)).await;
        assert!(retry.schedule(true, false, true).is_some());
    }

    #[test]
    fn waiting_for_approval_does_not_consume_the_restart_budget() {
        let mut retry = Recovery::default();
        for _ in 0..20 {
            assert!(retry.schedule(true, false, false).is_some());
            retry.advance(false);
        }
        assert_eq!(retry.schedule(true, false, false), None);
        assert!(retry.schedule(true, false, true).is_some());
        assert_eq!(retry.schedule(false, false, true), None);
    }
}
