//! Bounded, read-only transfer summaries. The message log owns membership,
//! visibility and ordering. The receiver and sender have distinct progress.
use super::*;
use mesh_talk_core::node::SearchContext;

const WINDOW: usize = 40;
const CARDS: usize = 8;

#[derive(uniffi::Record)]
pub struct RecipientProgress {
    pub done: u32,
    pub total: u32,
    pub delivered: bool,
    pub mixed_devices: bool,
    pub waiting: bool,
    pub declined: bool,
}

#[derive(uniffi::Record)]
pub struct TransferItem {
    pub id: String,
    pub sent_at_ms: u64,
    pub mine: bool,
    pub card: FileCard,
    pub status: Option<AttachmentStatus>,
    pub delivery: Option<RecipientProgress>,
}

#[derive(uniffi::Record)]
pub struct TransferPage {
    pub items: Vec<TransferItem>,
    pub before: Option<String>,
    pub refresh_after_ms: Option<u64>,
}

impl State {
    fn transfer_destination(&mut self, source: String) -> Result<MessageDestination> {
        if source.len() == 32 {
            key(&source)?;
            if self.contact_excluded(&source)? {
                return Err(MobileError::Unavailable);
            }
            Ok(MessageDestination::Account(source))
        } else {
            let group = self.readable_group(&source)?;
            if self.temporary_window(group)?.is_some() {
                return Err(MobileError::Unavailable);
            }
            Ok(MessageDestination::Channel(group))
        }
    }

    fn transfer_page(&mut self, source: String, before: Option<String>) -> Result<TransferPage> {
        self.attachment_routes(&source)?;
        let target = self.transfer_destination(source)?;
        let (mut rows, older) = if let Some(anchor) = before {
            let id = EventId::new(decode(&anchor)?);
            let mut rows = self
                .history_context(&target, id)?
                .ok_or(MobileError::Unavailable)?
                .messages;
            let at = rows
                .iter()
                .position(|entry| entry.id == id)
                .ok_or(MobileError::Unavailable)?;
            rows.truncate(at);
            (rows, at >= SearchContext::SIDE_LIMIT)
        } else {
            let rows = self.history_tail(&target, WINDOW + 1)?;
            let older = rows.len() > WINDOW;
            (rows, older)
        };
        if older {
            rows.remove(0);
        }
        let private = matches!(target, MessageDestination::Account(ref peer) if *peer != self.node.account_id());
        let now = self.node.expiry_now();
        let mut refresh_after_ms = None;
        let mut items = Vec::new();
        let mut before = None;
        while let Some(row) = rows.pop() {
            // Advance even on a page containing only text. The cursor is
            // exclusive, and never substitutes a nearby row after erasure.
            before = (older || !rows.is_empty()).then(|| hex::encode(row.id.as_bytes()));
            if row.expires_at_ms.is_some() {
                continue;
            }
            let (Some(card), Some(info)) = (file_card(&row), &row.file) else {
                continue;
            };
            if let Some(remaining) = self.retention.remaining(row.wall_clock, now) {
                if remaining == 0 {
                    continue;
                }
                refresh_after_ms = Some(remaining.min(refresh_after_ms.unwrap_or(u64::MAX)));
            }
            let delivery = if private && row.from_me {
                self.node
                    .outgoing_file_progress(row.id)
                    .map(|p| RecipientProgress {
                        done: p.done,
                        total: p.total,
                        delivered: p.delivered,
                        mixed_devices: p.mixed_devices,
                        waiting: p.consent == Some(ReceiveDecision::Pending),
                        declined: p.consent == Some(ReceiveDecision::Declined),
                    })
            } else {
                None
            };
            items.push(TransferItem {
                id: hex::encode(row.id.as_bytes()),
                sent_at_ms: row.wall_clock,
                mine: row.from_me,
                card,
                status: self.transfer_status(info).ok(),
                delivery,
            });
            if items.len() == CARDS {
                break;
            }
        }
        Ok(TransferPage {
            items,
            before,
            refresh_after_ms,
        })
    }
}

#[uniffi::export]
impl MobileSession {
    /// A list snapshot confers no authority to open an attachment.
    pub fn transfer_card(&self, source: String, message: String) -> Result<FileCard> {
        self.access(|s, _| {
            s.transfer_destination(source.clone())?;
            let row = s.retained_message(&source, &message)?;
            if row.expires_at_ms.is_some()
                || s.retention.remaining(row.wall_clock, s.node.expiry_now()) == Some(0)
            {
                return Err(MobileError::Unavailable);
            }
            file_card(&row).ok_or(MobileError::Unavailable)
        })
    }

    pub fn transfer_page(&self, source: String, before: Option<String>) -> Result<TransferPage> {
        self.access(|s, _| s.transfer_page(source, before))
    }
}
