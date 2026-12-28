//! A reveal is a fresh read of a single canonical message. Never put
//! revealed bytes in a window, search hit, transferable file or session.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::SearchReference;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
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

#[derive(uniffi::Record)]
pub struct RevealedMessage {
    pub body: Vec<u8>,
    pub image: bool,
    pub expires_in_ms: Option<u64>,
}

impl State {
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
            if row.expires_at_ms.is_some_and(|at| at <= now) {
                return Err(MobileError::Unavailable);
            }
            Ok(RevealedMessage {
                body,
                image,
                expires_in_ms: row.expires_at_ms.map(|at| at - now),
            })
        })
    }
}
