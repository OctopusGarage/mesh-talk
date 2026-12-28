//! A reveal is a fresh read of a single canonical message. Never put
//! revealed bytes in a window, search hit, transferable file or session.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::SearchReference;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protection {
    Click,
    Authenticate,
}

impl From<MessageProtection> for Protection {
    fn from(value: MessageProtection) -> Self {
        match value {
            MessageProtection::Click => Self::Click,
            MessageProtection::Authenticate => Self::Authenticate,
        }
    }
}

impl From<Protection> for MessageProtection {
    fn from(value: Protection) -> Self {
        match value {
            Protection::Click => Self::Click,
            Protection::Authenticate => Self::Authenticate,
        }
    }
}

#[derive(uniffi::Record)]
pub struct RevealedMessage {
    pub body: Vec<u8>,
    pub image: bool,
    pub expires_in_ms: Option<u64>,
}

impl State {
    // Protected sends stay in the composer until admission. Never publish a
    // second, ordinary PendingSend that would expose the protected body.
    pub(super) fn stage_protected(
        &mut self,
        account: &str,
        draft: Draft,
    ) -> Result<DocumentVersion> {
        let key = key(account)?;
        if self.recover_text(account)?.is_some() {
            return Err(MobileError::Conflict);
        }
        let _ = self.draft_version(account, &key)?;
        if let Some(doc) = self.node.account_document(&key).map_err(unavailable)? {
            let old = Draft::read(doc.payload(), &doc.meta.writer_device, &self.node.user_id())?;
            if old.pending_request == draft.pending_request {
                return if old.text == draft.text
                    && old.reply_to == draft.reply_to
                    && old.protection == draft.protection
                    && old.pending_expires_at_ms == draft.pending_expires_at_ms
                    && old
                        .pending_expires_at_ms
                        .is_none_or(|at| self.node.expiry_now() < at)
                {
                    Ok(doc.meta.version())
                } else {
                    Err(MobileError::Conflict)
                };
            }
        }
        self.check_text_deadline(account, draft.pending_expires_at_ms)?;
        if account != self.node.account_id() && !self.known_recipient(account)? {
            return Err(MobileError::Unavailable);
        }
        self.store(account, key, draft)
    }

    fn authorize_reveal(&mut self, password: &str) -> Result<()> {
        self.apply_login()?;
        if self.node.native_link_pending() {
            return Err(MobileError::Conflict);
        }
        self.verify_local_password(password)?;
        self.check_reveal_login()
    }

    fn check_reveal_login(&self) -> Result<()> {
        let revision = self.login.as_ref().map_or(0, |login| login.revision);
        if self.node.native_link_pending()
            || self
                .node
                .account_access_snapshot()
                .as_ref()
                .map_or(0, |s| s.revision())
                != revision
        {
            return Err(MobileError::Conflict);
        }
        Ok(())
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn send_protected(
        &self,
        account: String,
        text: String,
        reply_to: Option<String>,
        request_id: String,
        expires_at_ms: Option<u64>,
        protection: Protection,
    ) -> Result<String> {
        self.access(|s, runtime| {
            s.send(
                runtime,
                account,
                text,
                TextOrigin::Composer {
                    reply_to,
                    expires_at_ms,
                    protection: Some(protection),
                },
                request_id,
            )
        })
    }

    pub fn reveal_message(
        &self,
        source: String,
        message_id: String,
        password: Option<String>,
    ) -> Result<RevealedMessage> {
        let password = password.map(Zeroizing::new);
        self.access(|s, _| {
            let row = s.redacted_entry(&source, &message_id)?;
            let mode = row.protection.ok_or(MobileError::Unavailable)?;
            let image = row.file.is_some();
            if mode == MessageProtection::Authenticate {
                s.authorize_reveal(password.as_ref().ok_or(MobileError::Profile)?)?;
            }

            // The host cannot supply a policy or a file ID. Recheck the
            // exact reference after verification. Core owns recall, expiry,
            // matching image manifests and the protected-content decoder.
            let reference = if source.len() == 32 {
                SearchReference::Account {
                    account_id: source.clone(),
                    message_id: Some(row.id),
                }
            } else {
                SearchReference::Channel {
                    channel_id: s.readable_group(&source)?,
                    message_id: Some(row.id),
                }
            };
            let (current, body) = if image {
                s.node.protected_image_content(&reference)
            } else {
                s.node.protected_message_content(&reference)
            }
            .map_err(unavailable)?
            .ok_or(MobileError::Unavailable)?;
            if current != mode || body.is_empty() || (!image && body.len() > MAX_TEXT) {
                return Err(MobileError::Unavailable);
            }
            if mode == MessageProtection::Authenticate {
                s.check_reveal_login()?;
            }
            let now = s.node.expiry_now();
            let expires_in_ms = row
                .expires_at_ms
                .map(|at| at.saturating_sub(now))
                .into_iter()
                .chain(s.retention.remaining(row.wall_clock, now))
                .min();
            if expires_in_ms == Some(0) {
                return Err(MobileError::Unavailable);
            }
            Ok(RevealedMessage {
                body,
                image,
                expires_in_ms,
            })
        })
    }
}
