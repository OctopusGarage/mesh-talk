//! Phone-local unread evidence. A durable cut precedes the UI ACK. History
//! and linked read receipts remain authoritative when an arrival disappears.
use super::*;
use crate::MobileSession;
use mesh_talk_core::{
    node::{HostReception, HostReceptionPage, Node, ReceptionCursor},
    storage::record_log::EncryptedRecordLog,
};
use std::{collections::BTreeSet, path::PathBuf};

const MAX_UNREAD: usize = 8192;
const TURN: usize = 128;
type Id = [u8; 32];
type Row = (String, Id);
mod snapshot;
use snapshot::{Ledger, MAGIC};

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Arrival {
    clock: u64,
    pub(super) mentioned: bool,
}

#[derive(PartialEq, Eq, Clone, Copy)]
struct Visibility {
    history: u64,
    group_state: u64,
    controls: (u64, [u8; 32]),
    read_receipts: u64,
    shared: bool,
}

impl Ledger {
    fn len(&self) -> usize {
        self.chats.values().map(BTreeMap::len).sum()
    }

    fn remove(&mut self, (chat, id): &Row) {
        if let Some(rows) = self.chats.get_mut(chat) {
            rows.remove(id);
            if rows.is_empty() {
                self.chats.remove(chat);
            }
        }
    }
}

pub(crate) struct Reads {
    ledger: Ledger,
    has_groups: bool,
    path: PathBuf,
    file: Option<EncryptedRecordLog<Ledger>>,
    checked: Option<Visibility>,
    // One bounded pass at a time. A newer generation schedules a follow-up
    // after this one finishes, without restarting at the first account.
    review: Vec<Row>,
}

fn target(chat: &str) -> Result<MessageDestination> {
    if chat.len() == 32 {
        key(chat)?;
        Ok(MessageDestination::Account(chat.into()))
    } else {
        groups::channel(chat).map(MessageDestination::Channel)
    }
}

fn scope(chat: &str) -> DocumentConversation {
    if chat.len() == 32 {
        DocumentConversation::Account(chat.into())
    } else {
        DocumentConversation::Channel(chat.into())
    }
}

fn linked(node: &Node, chat: &str, id: &Id) -> bool {
    node.account_document_meta(&AccountDocumentKey::ReadReceipt {
        conversation: scope(chat),
        message_id: hex::encode(id),
    })
    .is_some()
}

impl Reads {
    pub(super) fn invalidate_retention(&mut self) {
        // Complete the current bounded pass before scanning any changed rows.
        self.checked = None;
    }

    fn open(state: &State, cursor: ReceptionCursor) -> Result<Self> {
        let account = state.node.account_id();
        let device = state.node.user_id();
        let path = state
            .profile
            .directory
            .join(format!("unread-{account}-{device}.log"));
        let (ledger, file) = Ledger::load(&path, &state.password, account, device, cursor)?;
        Ok(Self {
            has_groups: ledger.chats.keys().any(|key| key.len() == 64),
            ledger,
            path,
            file,
            checked: None,
            review: Vec::new(),
        })
    }

    fn commit(&mut self, next: Ledger, password: &str) -> Result<()> {
        if self.file.is_none() {
            self.file = Some(
                EncryptedRecordLog::open(&self.path, password, MAGIC)
                    .map_err(unavailable)?
                    .0,
            );
        }
        self.file
            .as_mut()
            .ok_or(MobileError::Unavailable)?
            .rewrite(std::slice::from_ref(&next))
            .map_err(unavailable)?;
        self.has_groups = next.chats.keys().any(|key| key.len() == 64);
        self.ledger = next;
        Ok(())
    }

    fn review_turn(&mut self, node: &Node, password: &str) -> Result<bool> {
        if self.ledger.chats.is_empty() {
            self.review.clear();
            self.checked = None;
            return Ok(false);
        }
        let revisions = *node.subscribe_desktop_ui_changes().borrow();
        let shared = node.device_sync_policy().history;
        let stamp = Visibility {
            group_state: if self.has_groups { revisions.state } else { 0 },
            history: node.account_history_revision(),
            controls: node.private_dm_control_revision(),
            read_receipts: revisions.read_receipts,
            shared,
        };
        if self.review.is_empty() && self.checked != Some(stamp) {
            self.review = self
                .ledger
                .chats
                .iter()
                .flat_map(|(chat, rows)| rows.keys().map(|id| (chat.clone(), *id)))
                .collect();
            self.checked = Some(stamp);
        }
        if self.review.is_empty() {
            return Ok(false);
        }
        let start = self.review.len().saturating_sub(TURN);
        let batch = &self.review[start..];
        let keys = batch
            .iter()
            .map(|(chat, id)| Ok((target(chat)?, EventId::new(*id))))
            .collect::<Result<Vec<_>>>()?;
        let retained = node.retained_message_arrivals(&keys).map_err(unavailable)?;
        let mut next = None;
        for (row, present) in batch.iter().zip(retained) {
            if !present || (shared && linked(node, &row.0, &row.1)) {
                next.get_or_insert_with(|| self.ledger.clone()).remove(row);
            }
        }
        if let Some(next) = next {
            self.commit(next, password)?;
        }
        self.review.truncate(start);
        Ok(start > 0 || self.checked != Some(stamp))
    }

    // Stop at the durable high-water limit. The existing reception cursor
    // keeps the unconsumed page until visible reads free capacity.
    fn include(
        &mut self,
        node: &Node,
        password: &str,
        page: &HostReceptionPage,
        name: &str,
        alerts: Option<&mut MessageAlerts>,
    ) -> Result<bool> {
        let shared = node.device_sync_policy().history;
        let live = alerts.as_ref().is_some_and(|a| a.accepts(page.after));
        let mut added = Vec::new();
        let mut next = None;
        for event in &page.receipts {
            let (chat, id, clock, eligible, group_text) = match event {
                HostReception::DirectMessage(dm) => {
                    let (Some(chat), Some(id)) = (&dm.from_account, dm.message_id) else {
                        continue;
                    };
                    if chat == &self.ledger.account || key(chat).is_err() {
                        continue;
                    }
                    (
                        chat.clone(),
                        id,
                        dm.authored_at,
                        dm.protection.is_none() && dm.text.len() <= MAX_TEXT,
                        None,
                    )
                }
                HostReception::ChannelMessage(row)
                    if !row.own_device
                        && !row.reception_only
                        && row.arrival_kind != "history_sync"
                        && row.protection.is_none()
                        && row.text.len() <= MAX_TEXT =>
                {
                    if node
                        .temporary_chat_info(row.channel_id)
                        .map_err(unavailable)?
                        .is_some()
                    {
                        continue;
                    }
                    (
                        hex::encode(row.channel_id.as_bytes()),
                        row.event_id,
                        row.wall_clock,
                        true,
                        std::str::from_utf8(&row.text).ok(),
                    )
                }
                _ => continue,
            };
            let id = *id.as_bytes();
            if id == [0; 32] || (shared && linked(node, &chat, &id)) {
                continue;
            }
            let ledger = next.get_or_insert_with(|| self.ledger.clone());
            let rows = ledger.chats.entry(chat);
            let candidate = (live && eligible).then(|| rows.key().clone());
            if let std::collections::btree_map::Entry::Vacant(entry) = rows.or_default().entry(id) {
                let mentioned =
                    group_text.is_some_and(|text| mesh_talk_app::mentions_display_name(text, name));
                entry.insert(Arrival { clock, mentioned });
                if let Some(chat) = candidate {
                    added.push((chat, id));
                }
            }
        }
        if let Some(mut next) = next {
            if next.len() > MAX_UNREAD {
                return Ok(false);
            }
            next.through = page.next;
            self.commit(next, password)?;
            if let Some(alerts) = alerts {
                alerts.record(added);
            }
        }
        Ok(true)
    }
}

impl State {
    pub(super) fn load_reads(&mut self) -> Result<()> {
        if self.reads.is_none() {
            self.reads = Some(Reads::open(self, self.cursor)?);
        }
        Ok(())
    }

    pub(crate) fn prepare_reads(
        &mut self,
        cursor: ReceptionCursor,
    ) -> Result<(Option<ReceptionCursor>, bool)> {
        self.load_reads()?;
        let reads = self.reads.as_mut().ok_or(MobileError::Unavailable)?;
        let more = reads.review_turn(&self.node, &self.password)?;
        let saved = reads.ledger.through;
        Ok(((saved.sequence > cursor.sequence).then_some(saved), more))
    }

    pub(crate) fn include_arrivals(&mut self, page: &HostReceptionPage) -> Result<bool> {
        self.reads
            .as_mut()
            .ok_or(MobileError::Unavailable)?
            .include(
                &self.node,
                &self.password,
                page,
                &self.name,
                self.alerts.as_mut(),
            )
    }

    pub(super) fn unread(&self, account: &str) -> Option<&BTreeMap<Id, Arrival>> {
        self.reads.as_ref()?.ledger.chats.get(account)
    }

    pub(super) fn group_muted(&self, group: &str) -> bool {
        self.reads
            .as_ref()
            .is_some_and(|reads| reads.ledger.muted.contains(group))
    }

    pub(super) fn group_attention(&self, group: &str, unread: u32) -> (bool, u32) {
        if !self.group_muted(group) {
            return (false, unread);
        }
        let mentions = self.unread(group).map_or(0, |rows| {
            rows.values().filter(|r| r.mentioned).count() as u32
        });
        (true, unread.min(mentions))
    }

    pub(super) fn read_summary(&self, chat: &str) -> (u32, Option<String>) {
        let unread = self.unread(chat);
        (
            unread.map_or(0, |rows| rows.len() as u32),
            unread.and_then(|rows| {
                rows.iter()
                    .min_by_key(|(_, arrival)| arrival.clock)
                    .map(|(id, _)| hex::encode(id))
            }),
        )
    }

    fn mark_visible(&mut self, chat: String, ids: Vec<String>) -> Result<()> {
        if ids.len() > TURN {
            return Err(MobileError::InvalidInput);
        }
        let ids = ids
            .iter()
            .map(|id| decode(id))
            .collect::<Result<BTreeSet<_>>>()?;
        let Some(unread) = self.unread(&chat) else {
            return Ok(());
        };
        let destination = target(&chat)?;
        let observed: Vec<_> = ids
            .into_iter()
            .filter(|id| unread.contains_key(id))
            .map(|id| (destination.clone(), EventId::new(id)))
            .collect();
        if observed.is_empty() {
            return Ok(());
        }
        let retained = self
            .node
            .retained_message_arrivals(&observed)
            .map_err(unavailable)?;
        let reads = self.reads.as_mut().ok_or(MobileError::Unavailable)?;
        let mut next = reads.ledger.clone();
        let shared = self.node.device_sync_policy().history;
        for ((_, id), present) in observed.into_iter().zip(retained) {
            if present && shared {
                self.node
                    .mark_account_message_seen_if(
                        scope(&chat),
                        hex::encode(id.as_bytes()),
                        |commit| commit(),
                    )
                    .map_err(unavailable)?;
            }
            next.remove(&(chat.clone(), *id.as_bytes()));
        }
        reads.commit(next, &self.password)
    }
}

#[uniffi::export]
impl MobileSession {
    /// Local attention never advances the reception cursor or sends a read receipt.
    pub fn set_group_muted(&self, group: String, muted: bool) -> Result<()> {
        self.access(|s, _| {
            let id = s.active_group(&group)?;
            if s.temporary_window(id)?.is_some() {
                return Err(MobileError::InvalidInput);
            }
            s.load_reads()?;
            let reads = s.reads.as_mut().ok_or(MobileError::Unavailable)?;
            if reads.ledger.muted.contains(&group) == muted {
                return Ok(());
            }
            let mut next = reads.ledger.clone();
            if muted {
                if next.muted.len() >= snapshot::MAX_MUTED {
                    return Err(MobileError::InvalidInput);
                }
                next.muted.insert(group);
            } else {
                next.muted.remove(&group);
            }
            reads.commit(next, &s.password)
        })
    }

    pub fn mark_visible(&self, account_id: String, ids: Vec<String>) -> Result<()> {
        key(&account_id)?;
        self.access(|s, _| s.mark_visible(account_id, ids))
    }

    pub fn mark_group_visible(&self, group: String, ids: Vec<String>) -> Result<()> {
        self.access(|s, _| {
            s.readable_group(&group)?;
            s.mark_visible(group, ids)
        })
    }
}
