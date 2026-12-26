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

struct Work {
    device: String,
    scan: Scan,
    sweep: [u8; 16],
    backlog: bool,
    retry: bool,
    ready: Instant,
    turns: u16,
}

impl Work {
    fn new(device: String) -> Self {
        Self {
            device,
            scan: Scan::default(),
            sweep: *uuid::Uuid::new_v4().as_bytes(),
            backlog: false,
            retry: false,
            ready: Instant::now(),
            turns: 0,
        }
    }
    fn resume(&mut self, result: Result<DiscussionTurn, NodeError>, negotiated: bool) -> bool {
        // Never let an untrusted, moving inventory drive a permanent loop.
        self.turns += 1;
        if self.turns >= 256 {
            return false;
        }
        match result {
            Ok(turn) => {
                self.retry = false;
                self.backlog |= turn.pending;
                if let Some(scan) = turn.next {
                    self.scan = scan;
                } else if std::mem::take(&mut self.backlog) {
                    self.scan = Scan::default();
                } else {
                    return false;
                }
                self.ready = Instant::now();
                true
            }
            Err(_) if negotiated && !self.retry => {
                self.retry = true;
                self.ready = Instant::now()
                    + RetrySchedule::<String, ()>::failure_delay(
                        &self.device,
                        1,
                        Duration::from_secs(1),
                        Duration::from_secs(3),
                    );
                true
            }
            Err(_) => false,
        }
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
        loop {
            if self.runtime_work.is_closed() {
                return;
            }
            if reload {
                active = self.discussion_session().is_some()
                    && self.forum_store.exchange_enabled().unwrap_or(false)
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
                            work.backlog = true;
                            work.sweep = *uuid::Uuid::new_v4().as_bytes();
                        } else {
                            queue.push_back(Work::new(device.clone()));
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
                    let result=session.exchange_turn(&work.device,work.scan,work.sweep,&mut negotiated).await;
                    if work.resume(result,negotiated){queue.push_back(work);}
                }
            }
        }
    }
}
