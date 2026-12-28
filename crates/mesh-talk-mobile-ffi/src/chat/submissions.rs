//! One encrypted phone-local action per chat, independent of portable drafts.
//! Only Core's request ledger proves admission. Recovery never sends on open.
use super::*;
use crate::MobileSession;
use mesh_talk_core::{node::REQUEST_RETRY_WINDOW_DAYS, storage::record_log::EncryptedRecordLog};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PENDING: usize = 64;
const MAGIC: &[u8; 6] = b"MTSUB2";
const LEGACY: &[u8; 6] = b"MTSUB1";
const REVIEW_AFTER: u64 = REQUEST_RETRY_WINDOW_DAYS * 86_400_000;

#[derive(uniffi::Record)]
pub struct PendingSend {
    pub request_id: String,
    pub text: String,
    pub reply_to: Option<String>,
    pub needs_review: bool,
    pub expires_at_ms: Option<u64>,
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Action {
    request_id: String,
    text: String,
    reply_to: Option<String>,
    prepared_ms: u64,
    draft_version: DocumentVersion,
    expires_at_ms: Option<u64>,
}

impl Action {
    fn pending(self, now: u64, expiry_now: u64) -> PendingSend {
        let needs_review = review(self.prepared_ms, now)
            || self
                .expires_at_ms
                .is_some_and(|at| expiry_now.max(now) >= at);
        let hidden = needs_review && self.expires_at_ms.is_some();
        PendingSend {
            request_id: self.request_id,
            text: if hidden { String::new() } else { self.text },
            reply_to: if hidden { None } else { self.reply_to },
            needs_review,
            expires_at_ms: self.expires_at_ms,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct LegacyAction {
    request_id: String,
    text: String,
    reply_to: Option<String>,
    prepared_ms: u64,
    draft_version: DocumentVersion,
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Snapshot<A = Action> {
    device: String,
    owner: String,
    actions: BTreeMap<String, A>,
}

impl Snapshot {
    fn upgrade(path: &std::path::Path, password: &str, owner: &str, device: &str) -> Result<()> {
        let (_, mut rows) =
            EncryptedRecordLog::<Snapshot<LegacyAction>>::open(path, password, LEGACY)
                .map_err(unavailable)?;
        let old = match rows.pop() {
            None => BTreeMap::new(),
            Some(saved)
                if saved.owner == owner
                    && saved.device == device
                    && rows.is_empty()
                    && saved.actions.len() <= MAX_PENDING =>
            {
                saved.actions
            }
            _ => return Err(MobileError::Unavailable),
        };
        let mut actions = BTreeMap::new();
        for (id, action) in old {
            key(&id)?;
            decode(&action.request_id)?;
            action.reply_to.as_deref().map(decode).transpose()?;
            if action.text.trim().is_empty() || action.text.len() > MAX_TEXT {
                return Err(MobileError::Unavailable);
            }
            actions.insert(
                id,
                Action {
                    request_id: action.request_id,
                    text: action.text,
                    reply_to: action.reply_to,
                    prepared_ms: action.prepared_ms,
                    draft_version: action.draft_version,
                    expires_at_ms: None,
                },
            );
        }
        super::snapshot::publish(
            path,
            password,
            MAGIC,
            &Self {
                owner: owner.into(),
                device: device.into(),
                actions,
            },
        )
    }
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
            let exists = path.try_exists().map_err(unavailable)?;
            if !create && !exists {
                return Ok(None);
            }
            if exists && super::snapshot::has_header(&path, LEGACY)? {
                Snapshot::upgrade(&path, &self.password, &owner, &device)?;
            }
            let (file, mut records) =
                EncryptedRecordLog::<Snapshot>::open(&path, &self.password, MAGIC)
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

    pub(super) fn recover_text(&mut self, account: &str) -> Result<Option<PendingSend>> {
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
        Ok(Some(action.pending(now_ms()?, self.node.expiry_now())))
    }

    // A retry must never publish the old text over a sibling's new draft.
    pub(crate) fn prepare_text(
        &mut self,
        account: &str,
        text: &str,
        reply: Option<&str>,
        request: &str,
        expires_at_ms: Option<u64>,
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
                || old.expires_at_ms != expires_at_ms
            {
                return Err(MobileError::Conflict);
            }
            return Ok(());
        }
        self.check_text_deadline(account, expires_at_ms)?;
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
                pending_expires_at_ms: expires_at_ms,
                protection: None,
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
                expires_at_ms,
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
        self.stage_text(account_id, text, reply_to, request_id, None)
    }

    pub fn stage_text(
        &self,
        account_id: String,
        text: String,
        reply_to: Option<String>,
        request_id: String,
        expires_at_ms: Option<u64>,
    ) -> Result<()> {
        self.access(|s, _| {
            s.prepare_text(
                &account_id,
                &text,
                reply_to.as_deref(),
                &request_id,
                expires_at_ms,
            )
        })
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
    fn v1_pending_text_upgrades_once_without_inventing_a_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending.log");
        let peer = "ab".repeat(16);
        let version = DocumentVersion {
            revision: 12,
            writer_device: "device".into(),
            content_hash: [9; 32],
        };
        let saved = Snapshot {
            owner: "alice".into(),
            device: "device".into(),
            actions: [(
                peer.clone(),
                LegacyAction {
                    request_id: "23".repeat(32),
                    text: "pending".into(),
                    reply_to: Some("19".repeat(32)),
                    prepared_ms: 41,
                    draft_version: version.clone(),
                },
            )]
            .into(),
        };
        let (mut file, _) = EncryptedRecordLog::open(&path, "pw", LEGACY).unwrap();
        file.append_durable(&saved).unwrap();
        drop(file);
        let original = std::fs::read(&path).unwrap();
        for (owner, device, password) in [
            ("other", "device", "pw"),
            ("alice", "new", "pw"),
            ("alice", "device", "bad"),
        ] {
            assert!(Snapshot::upgrade(&path, password, owner, device).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
        let stage = path.with_extension("upgrading");
        std::fs::write(&stage, b"interrupted").unwrap();
        Snapshot::upgrade(&path, "pw", "alice", "device").unwrap();
        assert!(!stage.exists());
        let (_, rows) = EncryptedRecordLog::<Snapshot>::open(&path, "pw", MAGIC).unwrap();
        assert_eq!(rows.len(), 1);
        let action = &rows[0].actions[&peer];
        assert_eq!(action.text, "pending");
        assert_eq!(action.request_id, "23".repeat(32));
        assert_eq!(action.reply_to, Some("19".repeat(32)));
        assert_eq!(action.prepared_ms, 41);
        assert_eq!(action.draft_version, version);
        assert_eq!(action.expires_at_ms, None);
    }

    #[test]
    fn timed_requests_hide_the_body_at_the_exact_cutoff_and_after_clock_rollback() {
        let action = Action {
            request_id: "4a".repeat(32),
            text: "transient".into(),
            reply_to: Some("19".repeat(32)),
            prepared_ms: 70,
            draft_version: DocumentVersion {
                revision: 1,
                writer_device: "device".into(),
                content_hash: [7; 32],
            },
            expires_at_ms: Some(100),
        };
        let retry = action.clone().pending(99, 99);
        assert!(!retry.needs_review);
        assert_eq!(retry.text, "transient");
        assert_eq!(retry.expires_at_ms, Some(100));
        for (now, floor) in [(100, 100), (69, 99), (98, 101)] {
            let pending = action.clone().pending(now, floor);
            assert!(pending.needs_review);
            assert!(pending.text.is_empty());
            assert!(pending.reply_to.is_none());
            assert_eq!(pending.request_id, action.request_id);
        }
    }

    #[test]
    fn an_uncertain_clock_or_expired_request_requires_review() {
        assert!(review(100, 99));
        assert!(!review(100, 100));
        assert!(!review(100, 99 + REVIEW_AFTER));
        assert!(review(100, 100 + REVIEW_AFTER));
    }
}
