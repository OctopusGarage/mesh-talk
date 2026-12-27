//! One encrypted phone-local action per chat, independent of portable drafts.
//! Only Core's request ledger proves admission. Recovery never sends on open.
use super::*;
use crate::MobileSession;
use mesh_talk_core::{node::REQUEST_RETRY_WINDOW_DAYS, storage::record_log::EncryptedRecordLog};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PENDING: usize = 64;
const REVIEW_AFTER: u64 = REQUEST_RETRY_WINDOW_DAYS * 86_400_000;

#[derive(uniffi::Record)]
pub struct PendingSend {
    pub request_id: String,
    pub text: String,
    pub reply_to: Option<String>,
    pub needs_review: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Action {
    request_id: String,
    text: String,
    reply_to: Option<String>,
    prepared_ms: u64,
    draft_version: DocumentVersion,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Snapshot {
    device: String,
    owner: String,
    actions: BTreeMap<String, Action>,
}

pub(crate) struct Submissions {
    file: EncryptedRecordLog<Snapshot>,
    snapshot: Snapshot,
}

pub(super) fn now_ms() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(unavailable)?
        .as_millis()
        .try_into()
        .map_err(unavailable)
}

fn review(prepared: u64, now: u64) -> bool {
    now < prepared || now - prepared >= REVIEW_AFTER
}

impl State {
    pub(super) fn pending_contacts(&mut self) -> Result<std::collections::BTreeSet<String>> {
        Ok(self
            .load_submissions(false)?
            .map(|s| s.snapshot.actions.keys().cloned().collect())
            .unwrap_or_default())
    }

    fn load_submissions(&mut self, create: bool) -> Result<Option<&mut Submissions>> {
        if self.submissions.is_none() {
            let owner = self.node.account_id();
            let device = self.node.user_id();
            let path = self
                .profile
                .directory
                .join(format!("submissions-{owner}-{device}.log"));
            if !create && !path.try_exists().map_err(unavailable)? {
                return Ok(None);
            }
            let (file, mut records) =
                EncryptedRecordLog::<Snapshot>::open(&path, &self.password, b"MTSUB1")
                    .map_err(unavailable)?;
            let snapshot = match records.pop() {
                Some(saved)
                    if saved.owner == owner
                        && saved.device == device
                        && saved.actions.len() <= MAX_PENDING
                        && records.is_empty() =>
                {
                    saved
                }
                Some(_) => return Err(MobileError::Unavailable),
                None => Snapshot {
                    owner,
                    device,
                    actions: BTreeMap::new(),
                },
            };
            self.submissions = Some(Submissions { file, snapshot });
        }
        Ok(self.submissions.as_mut())
    }

    fn update_action(&mut self, account: &str, action: Option<Action>) -> Result<()> {
        let store = self
            .load_submissions(true)?
            .ok_or(MobileError::Unavailable)?;
        let mut next = store.snapshot.clone();
        if let Some(action) = action {
            next.actions.insert(account.to_owned(), action);
        } else {
            next.actions.remove(account);
        }
        if store.file.rewrite(std::slice::from_ref(&next)).is_err() {
            // A failed replace may have reached disk. Reload before deciding.
            self.submissions = None;
            return Err(MobileError::Unavailable);
        }
        store.snapshot = next;
        Ok(())
    }

    fn action(&mut self, account: &str) -> Result<Option<Action>> {
        key(account)?;
        Ok(self
            .load_submissions(false)?
            .and_then(|s| s.snapshot.actions.get(account).cloned()))
    }

    pub(super) fn finish_text(&mut self, account: &str, request: &str) -> Result<()> {
        let action = self
            .action(account)?
            .filter(|a| a.request_id == request)
            .ok_or(MobileError::Conflict)?;
        let key = key(account)?;
        if self
            .node
            .account_document_meta(&key)
            .is_some_and(|m| m.version() == action.draft_version)
        {
            self.clear(account, key, action.draft_version)?;
        }
        self.update_action(account, None)
    }

    fn recover_text(&mut self, account: &str) -> Result<Option<PendingSend>> {
        let Some(action) = self.action(account)? else {
            return Ok(None);
        };
        if let Some((destination, _)) = self
            .node
            .message_request_receipt(&decode(&action.request_id)?)
        {
            if destination != MessageDestination::Account(account.to_owned()) {
                return Err(MobileError::Conflict);
            }
            self.finish_text(account, &action.request_id)?;
            return Ok(None);
        }
        Ok(Some(PendingSend {
            request_id: action.request_id,
            text: action.text,
            reply_to: action.reply_to,
            needs_review: review(action.prepared_ms, now_ms()?),
        }))
    }

    // A retry must never publish the old text over a sibling's new draft.
    pub(crate) fn prepare_text(
        &mut self,
        account: &str,
        text: &str,
        reply: Option<&str>,
        request: &str,
    ) -> Result<()> {
        key(account)?;
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return Err(MobileError::InvalidInput);
        }
        reply.map(decode).transpose()?;
        let request_id = decode(request)?;
        if self.node.message_request_receipt(&request_id).is_some() {
            // Admission validates the original content against the retained digest.
            return Ok(());
        }
        if let Some(old) = self.recover_text(account)? {
            if old.needs_review
                || old.request_id != request
                || old.text != text
                || old.reply_to.as_deref() != reply
            {
                return Err(MobileError::Conflict);
            }
            return Ok(());
        }
        if account != self.node.account_id() && !self.known_recipient(account)? {
            return Err(MobileError::Unavailable);
        }
        let actions = &self
            .load_submissions(true)?
            .ok_or(MobileError::Unavailable)?
            .snapshot
            .actions;
        if actions.values().any(|other| other.request_id == request) {
            return Err(MobileError::Conflict);
        }
        if actions.len() >= MAX_PENDING {
            return Err(MobileError::Unavailable);
        }
        let prepared_ms = now_ms()?;
        let draft_version = self.store(
            account,
            key(account)?,
            Draft {
                text: text.to_owned(),
                reply_to: reply.map(str::to_owned),
                pending_request: Some(request.to_owned()),
            },
        )?;
        self.update_action(
            account,
            Some(Action {
                request_id: request.to_owned(),
                text: text.to_owned(),
                reply_to: reply.map(str::to_owned),
                prepared_ms,
                draft_version,
            }),
        )
    }
}

#[uniffi::export]
impl MobileSession {
    /// Reserve the exact action before releasing the composer for the next edit.
    /// No participant or delivery attempt starts from this operation.
    pub fn stage_send(
        &self,
        account_id: String,
        text: String,
        reply_to: Option<String>,
        request_id: String,
    ) -> Result<()> {
        self.access(|s, _| s.prepare_text(&account_id, &text, reply_to.as_deref(), &request_id))
    }

    pub fn pending_send(&self, account_id: String) -> Result<Option<PendingSend>> {
        self.access(|s, _| s.recover_text(&account_id))
    }

    pub fn discard_send(&self, account_id: String, request_id: String) -> Result<()> {
        self.access(|s, _| s.finish_text(&account_id, &request_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_uncertain_clock_or_expired_request_requires_review() {
        assert!(review(100, 99));
        assert!(!review(100, 100));
        assert!(!review(100, 99 + REVIEW_AFTER));
        assert!(review(100, 100 + REVIEW_AFTER));
    }
}
