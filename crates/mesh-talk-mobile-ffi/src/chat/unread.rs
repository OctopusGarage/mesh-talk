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

#[derive(PartialEq, Eq, Clone, Copy)]
struct Visibility {
    history: u64,
    controls: (u64, [u8; 32]),
    read_receipts: u64,
    shared: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Ledger {
    account: String,
    device: String,
    through: ReceptionCursor,
    // Only logical IDs and presentation clocks. Never store message bodies.
    chats: BTreeMap<String, BTreeMap<Id, u64>>,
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
    path: PathBuf,
    file: Option<EncryptedRecordLog<Ledger>>,
    checked: Option<Visibility>,
    // One bounded pass at a time. A newer generation schedules a follow-up
    // after this one finishes, without restarting at the first account.
    review: Vec<Row>,
}

fn linked(node: &Node, chat: &str, id: &Id) -> bool {
    node.account_document_meta(&AccountDocumentKey::ReadReceipt {
        conversation: DocumentConversation::Account(chat.to_owned()),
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
        let mut ledger = Ledger {
            account,
            device,
            through: cursor,
            chats: BTreeMap::new(),
        };
        let mut file = None;
        if path.try_exists().map_err(unavailable)? {
            let (opened, mut entries) =
                EncryptedRecordLog::<Ledger>::open(&path, &state.password, b"MTURD1")
                    .map_err(unavailable)?;
            if let Some(saved) = entries.pop() {
                if !entries.is_empty()
                    || saved.account != ledger.account
                    || saved.device != ledger.device
                    || saved.through.epoch != cursor.epoch
                    || saved.len() > MAX_UNREAD
                {
                    return Err(MobileError::Unavailable);
                }
                ledger = saved;
            }
            file = Some(opened);
        }
        Ok(Self {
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
                EncryptedRecordLog::open(&self.path, password, b"MTURD1")
                    .map_err(unavailable)?
                    .0,
            );
        }
        self.file
            .as_mut()
            .ok_or(MobileError::Unavailable)?
            .rewrite(std::slice::from_ref(&next))
            .map_err(unavailable)?;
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
        let keys: Vec<_> = batch
            .iter()
            .map(|(chat, id)| (chat.clone(), EventId::new(*id)))
            .collect();
        let retained = node.retained_account_arrivals(&keys).map_err(unavailable)?;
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
    fn include(&mut self, node: &Node, password: &str, page: &HostReceptionPage) -> Result<bool> {
        let shared = node.device_sync_policy().history;
        let mut next = None;
        for event in &page.receipts {
            let HostReception::DirectMessage(dm) = event else {
                continue;
            };
            let (Some(chat), Some(id)) = (&dm.from_account, dm.message_id) else {
                continue;
            };
            let id = *id.as_bytes();
            if chat == &self.ledger.account
                || key(chat).is_err()
                || id == [0; 32]
                || (shared && linked(node, chat, &id))
            {
                continue;
            }
            let ledger = next.get_or_insert_with(|| self.ledger.clone());
            ledger
                .chats
                .entry(chat.clone())
                .or_default()
                .entry(id)
                .or_insert(dm.authored_at);
        }
        if let Some(mut next) = next {
            if next.len() > MAX_UNREAD {
                return Ok(false);
            }
            next.through = page.next;
            self.commit(next, password)?;
        }
        Ok(true)
    }
}

impl State {
    pub(crate) fn prepare_reads(
        &mut self,
        cursor: ReceptionCursor,
    ) -> Result<(Option<ReceptionCursor>, bool)> {
        if self.reads.is_none() {
            self.reads = Some(Reads::open(self, cursor)?);
        }
        let reads = self.reads.as_mut().ok_or(MobileError::Unavailable)?;
        let more = reads.review_turn(&self.node, &self.password)?;
        let saved = reads.ledger.through;
        Ok(((saved.sequence > cursor.sequence).then_some(saved), more))
    }

    pub(crate) fn include_arrivals(&mut self, page: &HostReceptionPage) -> Result<bool> {
        self.reads
            .as_mut()
            .ok_or(MobileError::Unavailable)?
            .include(&self.node, &self.password, page)
    }

    pub(super) fn unread(&self, account: &str) -> Option<&BTreeMap<Id, u64>> {
        self.reads.as_ref()?.ledger.chats.get(account)
    }

    fn mark_visible(&mut self, account: String, ids: Vec<String>) -> Result<()> {
        key(&account)?;
        if ids.len() > TURN {
            return Err(MobileError::InvalidInput);
        }
        let ids = ids
            .iter()
            .map(|id| decode(id))
            .collect::<Result<BTreeSet<_>>>()?;
        let Some(unread) = self.unread(&account) else {
            return Ok(());
        };
        let observed: Vec<_> = ids
            .into_iter()
            .filter(|id| unread.contains_key(id))
            .map(|id| (account.clone(), EventId::new(id)))
            .collect();
        if observed.is_empty() {
            return Ok(());
        }
        let retained = self
            .node
            .retained_account_arrivals(&observed)
            .map_err(unavailable)?;
        let reads = self.reads.as_mut().ok_or(MobileError::Unavailable)?;
        let mut next = reads.ledger.clone();
        let shared = self.node.device_sync_policy().history;
        for ((chat, id), present) in observed.into_iter().zip(retained) {
            if present && shared {
                self.node
                    .mark_account_message_seen_if(
                        DocumentConversation::Account(chat.clone()),
                        hex::encode(id.as_bytes()),
                        |commit| commit(),
                    )
                    .map_err(unavailable)?;
            }
            next.remove(&(chat, *id.as_bytes()));
        }
        reads.commit(next, &self.password)
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn mark_visible(&self, account_id: String, ids: Vec<String>) -> Result<()> {
        self.access(|s, _| s.mark_visible(account_id, ids))
    }
}
