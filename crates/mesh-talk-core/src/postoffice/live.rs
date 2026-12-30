//! Volatile hints for the existing federation and upstream writers.
//! A hint never owns custody, a cursor, or permission to export.
use super::{IndexedPostOffice, office_ingress::MAX_ACCOUNT_ROUTES};
use crate::eventlog::{ConversationId, EventId};
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::broadcast;

/// Which writer first committed this envelope here. Only ingress from
/// outside the federation may initiate a search. This is never persisted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArrivalSource {
    Participant,
    Upstream,
    Federation,
}

#[derive(Clone, Copy)]
pub struct Arrival {
    pub mailbox: ConversationId,
    pub id: EventId,
    pub source: ArrivalSource,
}

type Scopes = Mutex<HashSet<[u8; 32]>>;
pub struct Outlet(Arc<Scopes>);

impl Outlet {
    /// Replace only after the authorized inventory snapshot has committed.
    pub fn replace(&self, scopes: impl Iterator<Item = [u8; 32]>) {
        *self.0.lock().expect("outlet") = scopes.take(MAX_ACCOUNT_ROUTES).collect();
    }
    pub fn clear(&self) {
        self.0.lock().expect("outlet").clear();
    }
}

pub(crate) struct LiveMail {
    pub arrivals: broadcast::Sender<Arrival>,
    outlets: Mutex<Vec<Weak<Scopes>>>,
    participants: Mutex<Vec<Weak<Scopes>>>,
    recent: Mutex<VecDeque<(ConversationId, Instant)>>,
    repaired: Mutex<VecDeque<(EventId, Instant)>>,
}

impl Default for LiveMail {
    fn default() -> Self {
        Self {
            arrivals: broadcast::channel(64).0,
            outlets: Mutex::default(),
            participants: Mutex::default(),
            recent: Mutex::default(),
            repaired: Mutex::default(),
        }
    }
}

impl LiveMail {
    // A directed offer and inventory repair race for the same durable row.
    // Only an authenticated terminal offer can spend this hint, once. Do
    // not broadcast history into the live queue or retain any ciphertext.
    pub(super) fn note_repair(&self, id: EventId, now: Instant) {
        let mut recent = self.repaired.lock().expect("recent repairs");
        if recent.len() == 64 {
            recent.pop_front();
        }
        recent.push_back((id, now + Duration::from_secs(120)));
    }

    pub(super) fn take_repair(&self, id: EventId, now: Instant) -> bool {
        let mut recent = self.repaired.lock().expect("recent repairs");
        let Some(pos) = recent.iter().position(|(candidate, _)| *candidate == id) else {
            return false;
        };
        recent.remove(pos).is_some_and(|(_, until)| until > now)
    }

    // Cover the gap between a deposit and the next watch, including
    // senders that only support incremental reads. No timer owns the hint.
    pub(super) fn note_participant(&self, mailbox: ConversationId, now: Instant) {
        let mut recent = self.recent.lock().expect("recent participants");
        recent.retain(|(scope, until)| *scope != mailbox && *until > now);
        if recent.len() == 256 {
            recent.pop_front();
        }
        recent.push_back((mailbox, now + Duration::from_secs(120)));
    }

    fn has_participant(&self, mailbox: &ConversationId, now: Instant) -> bool {
        let recent = self.recent.lock().expect("recent participants");
        recent
            .iter()
            .rev()
            .any(|(scope, until)| scope == mailbox && *until > now)
    }
}

impl IndexedPostOffice {
    pub fn subscribe_arrivals(&self) -> broadcast::Receiver<Arrival> {
        self.state.live.arrivals.subscribe()
    }
    pub fn live_outlet(&self) -> Outlet {
        Self::register(&self.state.live.outlets, 8)
    }
    pub(crate) fn participant_watch(&self) -> Outlet {
        Self::register(&self.state.live.participants, 64)
    }
    fn register(registry: &Mutex<Vec<Weak<Scopes>>>, limit: usize) -> Outlet {
        let scopes = Arc::new(Scopes::default());
        let mut outlets = registry.lock().expect("live outlets");
        outlets.retain(|entry| entry.strong_count() != 0);
        if outlets.len() < limit {
            outlets.push(Arc::downgrade(&scopes));
        }
        Outlet(scopes)
    }
    pub fn has_live_outlet(&self, mailbox: &ConversationId) -> bool {
        Self::registered(&self.state.live.outlets, mailbox)
    }
    pub(crate) fn has_live_participant(&self, mailbox: &ConversationId) -> bool {
        self.state.live.has_participant(mailbox, Instant::now())
            || Self::registered(&self.state.live.participants, mailbox)
    }
    fn registered(registry: &Mutex<Vec<Weak<Scopes>>>, mailbox: &ConversationId) -> bool {
        registry
            .lock()
            .expect("live outlets")
            .iter()
            .filter_map(Weak::upgrade)
            .any(|scopes| scopes.lock().expect("outlet").contains(mailbox.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directed_repair_promotions_are_bounded_expiring_and_single_use() {
        let live = LiveMail::default();
        let now = Instant::now();
        let id = |n| EventId::new([n; 32]);
        for n in 0..=64 {
            live.note_repair(id(n), now);
        }
        assert!(!live.take_repair(id(0), now));
        assert!(live.take_repair(id(1), now));
        assert!(!live.take_repair(id(1), now));
        assert!(!live.take_repair(id(64), now + Duration::from_secs(120)));
    }

    #[test]
    fn recent_participant_hints_are_bounded_and_expire_even_when_idle() {
        let live = LiveMail::default();
        let now = Instant::now();
        let first = ConversationId::new([0; 32]);
        for i in 0..=255u8 {
            live.note_participant(ConversationId::new([i; 32]), now);
        }
        let last = ConversationId::new([3; 32]);
        live.note_participant(last, now + Duration::from_secs(1));
        assert!(live.has_participant(&first, now));
        let mut extra = [0; 32];
        extra[0] = 1;
        live.note_participant(ConversationId::new(extra), now + Duration::from_secs(2));
        assert!(!live.has_participant(&first, now + Duration::from_secs(2)));
        assert_eq!(live.recent.lock().unwrap().len(), 256);
        assert!(live.has_participant(&last, now + Duration::from_secs(120)));
        assert!(!live.has_participant(&last, now + Duration::from_secs(121)));
    }
}
