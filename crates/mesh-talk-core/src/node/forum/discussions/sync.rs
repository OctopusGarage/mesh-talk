//! One serial, event-driven queue owned by the participant runtime. Each
//! connection yields to the next peer, even while an inventory is incomplete.
use super::*;
use crate::node::delivery_retry::RetrySchedule;
use exchange::Scan;
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};
use tokio::time::Instant;

#[derive(Default)]
struct Progress {
    scan: Scan,
    backlog: bool,
    retry: bool,
}

#[derive(Default, Clone, Copy)]
struct Enabled {
    legacy: bool,
    relay: bool,
}

struct Work {
    device: String,
    legacy: Option<Progress>,
    relay: Option<Progress>,
    prefer_relay: bool,
    sweep: [u8; 16],
    ready: Instant,
    turns: u16,
}

impl Work {
    fn new(device: String, enabled: Enabled) -> Self {
        Self {
            device,
            legacy: enabled.legacy.then(Progress::default),
            relay: enabled.relay.then(Progress::default),
            prefer_relay: true,
            sweep: *uuid::Uuid::new_v4().as_bytes(),
            ready: Instant::now(),
            turns: 0,
        }
    }

    fn revisit(&mut self, enabled: Enabled) {
        for (progress, active) in [
            (&mut self.legacy, enabled.legacy),
            (&mut self.relay, enabled.relay),
        ] {
            if !active {
                *progress = None;
            } else if let Some(p) = progress {
                p.backlog = true;
            } else {
                *progress = Some(Progress::default())
            }
        }
        self.sweep = *uuid::Uuid::new_v4().as_bytes();
    }

    // Two independent scans share one queue position and one turn limit.
    // A failed negotiation never translates a grant to the other protocol.
    fn next(&self) -> (bool, Scan) {
        if let Some(p) = &self.relay
            && (self.prefer_relay || self.legacy.is_none())
        {
            (true, p.scan)
        } else {
            (
                false,
                self.legacy.as_ref().expect("active discussion work").scan,
            )
        }
    }

    fn resume(
        &mut self,
        relay: bool,
        result: &Result<DiscussionTurn, NodeError>,
        negotiated: bool,
    ) -> bool {
        self.turns += 1;
        if self.turns >= 256 {
            return false;
        }
        self.prefer_relay = !relay;
        self.ready = Instant::now();
        let slot = if relay {
            &mut self.relay
        } else {
            &mut self.legacy
        };
        let p = slot.as_mut().expect("active discussion work");
        match result {
            Ok(turn) => {
                p.retry = false;
                p.backlog |= turn.pending;
                if let Some(scan) = turn.next {
                    p.scan = scan
                } else if std::mem::take(&mut p.backlog) {
                    p.scan = Scan::default()
                } else {
                    *slot = None
                }
            }
            Err(_) if negotiated && !p.retry => {
                p.retry = true;
                self.ready += RetrySchedule::<String, ()>::failure_delay(
                    &self.device,
                    1,
                    Duration::from_secs(1),
                    Duration::from_secs(3),
                );
            }
            Err(_) => *slot = None,
        }
        self.relay.is_some() || self.legacy.is_some()
    }
}

impl Node {
    pub(in crate::node) async fn run_discussion_sync(self: &Arc<Self>) {
        // Subscribe before consulting persistent consent. Notifications carry
        // no IDs, coalesce during a turn and are never delivery evidence.
        let mut roster = self.subscribe_roster_changes();
        let mut network = self.subscribe_network_changes();
        let mut previous = BTreeMap::new();
        let mut queue = VecDeque::<Work>::new();
        let mut reload = true;
        let mut routes_changed = false;
        let mut active = false;
        let mut enabled = Enabled::default();
        loop {
            if self.runtime_work.is_closed() {
                return;
            }
            if reload {
                enabled = if self.discussion_session().is_some() {
                    self.account_blocking(|node| {
                        Ok(Enabled {
                            legacy: node.legacy_network() && node.forum_store.exchange_enabled()?,
                            relay: node.forum_store.selective_enabled()?,
                        })
                    })
                    .await
                    .unwrap_or_default()
                } else {
                    Enabled::default()
                };
                active = (enabled.legacy || enabled.relay)
                    && self.forum_effective_scope(true) != ForumSharingScope::Off;
                routes_changed = true;
            }
            if routes_changed {
                let mut routes = BTreeMap::new();
                if active {
                    let scope = self.forum_effective_scope(true);
                    for (peer, addr) in self.direct_service_candidates(scope) {
                        if let Some(cert) = peer.account_cert
                            && cert.account_ed25519_pub != self.account.public().ed25519_pub
                        {
                            routes.insert(peer.user_id, (cert.account_ed25519_pub, addr));
                        }
                    }
                }
                queue.retain(|work| {
                    routes.contains_key(&work.device)
                        && previous.get(&work.device) == routes.get(&work.device)
                });
                for (device, route) in &routes {
                    if reload || previous.get(device) != Some(route) {
                        if let Some(work) = queue.iter_mut().find(|work| &work.device == device) {
                            // Keep the round-robin position. Revisit earlier
                            // offers if the local selection changed mid-scan.
                            work.revisit(enabled);
                        } else {
                            queue.push_back(Work::new(device.clone(), enabled));
                        }
                    }
                }
                previous = routes;
                reload = false;
                routes_changed = false;
            }
            let due = queue.iter().map(|w| w.ready).min();
            tokio::select! {
                _=self.forum_catalog.discussion_changed.notified()=>reload=true,
                _=self.forum_store.selective_work.notified()=>reload=true,
                state=roster.changed(), if active=>{if state.is_err(){return;} routes_changed=true;},
                state=network.changed(), if active=>{if state.is_err(){return;} reload=true;},
                _=async {
                    let when=due.expect("pending discussion work");
                    if when>Instant::now() {tokio::time::sleep_until(when).await;}
                },if due.is_some()=>{
                    let now=Instant::now();
                    let Some(i)=queue.iter().position(|w|w.ready<=now) else {continue;};
                    let mut work=queue.remove(i).expect("queued turn");
                    let Some(session)=self.discussion_session() else {reload=true;continue;};
                    let mut negotiated=false;
                    let (relay,scan)=work.next();
                    let result=if relay{
                        session.relay_turn(&work.device,scan,None,work.sweep,&mut negotiated).await
                    }else{
                        session.exchange_turn(&work.device,scan,work.sweep,&mut negotiated).await
                    };
                    if work.resume(relay,&result,negotiated){queue.push_back(work);}
                    #[cfg(test)]
                    if let Some(turns) = self.forum_catalog.discussion_turns.get() {
                        turns.try_send((result.ok(), queue.is_empty())).expect("discussion observer overflow");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selective_and_legacy_scans_share_turns_but_never_progress_or_retries() {
        let both = Enabled {
            legacy: true,
            relay: true,
        };
        let mut work = Work::new("peer".into(), both);
        let scan = Scan {
            outbound: 11,
            inbound: 4,
        };
        let partial = Ok(DiscussionTurn {
            next: Some(scan),
            ..Default::default()
        });
        assert_eq!(work.next(), (true, Scan::default()));
        assert!(work.resume(true, &partial, true));
        assert_eq!(work.next(), (false, Scan::default()));
        let failed = Err(unavailable());
        assert!(work.resume(false, &failed, true));
        assert_eq!(work.next(), (true, scan));
        let finished = Ok(DiscussionTurn::default());
        work.revisit(both);
        assert!(work.resume(true, &finished, true));
        assert_eq!(work.next(), (false, Scan::default()));
        assert!(work.resume(false, &failed, true));
        assert_eq!(work.next(), (true, Scan::default()));
        assert!(!work.resume(true, &finished, true));

        let mut work = Work::new("peer".into(), both);
        assert!(work.resume(true, &failed, false));
        assert_eq!(work.next(), (false, Scan::default()));
        assert!(!work.resume(false, &finished, true));

        let mut work = Work::new("peer".into(), both);
        for turn in 1..=256 {
            let (relay, _) = work.next();
            assert_eq!(relay, turn % 2 == 1);
            assert_eq!(work.resume(relay, &partial, true), turn < 256);
        }
    }
}
