//! Volatile hints for the existing federation and upstream writers.
//! A hint never owns custody, a cursor, or permission to export.
use super::{IndexedPostOffice, office_ingress::MAX_ACCOUNT_ROUTES};
use crate::eventlog::{ConversationId, EventId};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::broadcast;

#[derive(Clone, Copy)]
pub struct Arrival {
    pub mailbox: ConversationId,
    pub id: EventId,
    pub local: bool,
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
}

impl Default for LiveMail {
    fn default() -> Self {
        Self {
            arrivals: broadcast::channel(64).0,
            outlets: Mutex::default(),
        }
    }
}

impl IndexedPostOffice {
    pub fn subscribe_arrivals(&self) -> broadcast::Receiver<Arrival> {
        self.state.live.arrivals.subscribe()
    }
    pub fn live_outlet(&self) -> Outlet {
        let scopes = Arc::new(Scopes::default());
        let mut outlets = self.state.live.outlets.lock().expect("live outlets");
        outlets.retain(|entry| entry.strong_count() != 0);
        if outlets.len() < 8 {
            outlets.push(Arc::downgrade(&scopes));
        }
        Outlet(scopes)
    }
    pub fn has_live_outlet(&self, mailbox: &ConversationId) -> bool {
        self.state
            .live
            .outlets
            .lock()
            .expect("live outlets")
            .iter()
            .filter_map(Weak::upgrade)
            .any(|scopes| scopes.lock().expect("outlet").contains(mailbox.as_bytes()))
    }
}
