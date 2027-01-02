//! Disposable evidence for one system notification. The unread ledger
//! remains the only durable owner. No notification can advance its cursor.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::ReceptionCursor;
use std::collections::{BTreeSet, VecDeque};

const MAX_HINTS: usize = 64;

struct Hint {
    chat: String,
    id: [u8; 32],
    fresh: bool,
}

pub(crate) struct MessageAlerts {
    after: ReceptionCursor,
    hints: VecDeque<Hint>,
}

impl MessageAlerts {
    pub(super) fn accepts(&self, cursor: ReceptionCursor) -> bool {
        self.after.epoch == cursor.epoch && self.after.sequence <= cursor.sequence
    }

    pub(crate) fn through(
        &self,
        cursor: ReceptionCursor,
        head: ReceptionCursor,
    ) -> ReceptionCursor {
        if !self.accepts(cursor) && self.accepts(head) {
            self.after
        } else {
            head
        }
    }

    pub(super) fn record(&mut self, rows: Vec<(String, [u8; 32])>) {
        for (chat, id) in rows {
            if self.hints.len() == MAX_HINTS {
                self.hints.pop_front();
            }
            self.hints.push_back(Hint {
                chat,
                id,
                fresh: true,
            });
        }
    }
}

impl State {
    pub(super) fn current_alert(&self, chat: &str) -> bool {
        self.alerts.as_ref().is_some_and(|alerts| {
            alerts.hints.iter().any(|hint| {
                !hint.fresh
                    && hint.chat == chat
                    && self
                        .unread(chat)
                        .and_then(|ids| ids.get(&hint.id))
                        .is_some_and(|arrival| !self.group_muted(chat) || arrival.mentioned)
            })
        })
    }

    pub(crate) fn project_alerts(&mut self, inbox: &mut Inbox) {
        let Some(mut alerts) = self.alerts.take() else {
            return;
        };
        let mut active = BTreeSet::new();
        let mut fresh = BTreeSet::new();
        let mut groups = BTreeMap::new();
        alerts.hints.retain_mut(|hint| {
            let chat = &hint.chat;
            if chat.len() == 32 && self.excluded_from_inbox(chat) {
                return false;
            }
            let Some(arrival) = self.unread(chat).and_then(|ids| ids.get(&hint.id)) else {
                return false;
            };
            if self.group_muted(chat) && !arrival.mentioned {
                return false;
            }
            if hint.fresh {
                if chat.len() == 64
                    && !*groups
                        .entry(chat.clone())
                        .or_insert_with(|| self.active_group(chat).is_ok())
                {
                    return false;
                }
                fresh.insert(chat.clone());
                hint.fresh = false;
            }
            active.insert(chat.clone());
            true
        });
        inbox.new_alerts = fresh.into_iter().collect();
        inbox.active_alerts = active.into_iter().collect();
        self.alerts = Some(alerts);
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn set_message_alerts(&self, enabled: bool) -> Result<()> {
        self.access(|s, _| {
            if !enabled {
                s.alerts = None;
            } else if s.lan.is_none() {
                return Err(MobileError::Network);
            } else {
                s.alerts = Some(MessageAlerts {
                    after: s.node.reception_head().map_err(unavailable)?,
                    hints: VecDeque::new(),
                });
            }
            Ok(())
        })
    }
}
