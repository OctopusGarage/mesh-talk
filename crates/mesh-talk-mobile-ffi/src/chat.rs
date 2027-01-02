//! Read projections are disposable. The core account document, outgoing
//! request record and history remain authoritative after process death.
mod actions;
mod alerts;
mod call_history;
mod calls;
mod voice;
pub(crate) use alerts::MessageAlerts;
pub use call_history::{CallCheckpoint, CallDetails, CallLine, CallResult};
pub use calls::{CallDispatch, DirectSignal, IncomingCallSignal};
pub use voice::{IncomingVoiceSignal, MobileConference, VoiceSignal};
pub(crate) mod attachments;
pub use actions::{ReactionCount, ReactionCounts};
mod contacts;
pub use contacts::{ContactLabel, ContactProfile};
mod directory;
mod expiry;
pub(crate) use expiry::TextTimers;
mod favorites;
mod follow_ups;
pub(crate) use follow_ups::FollowUps;
pub use follow_ups::{FollowUpItem, FollowUpPage, FollowUpRef, FollowUpTarget};
mod forwarding;
pub use forwarding::{ForwardOutcome, ForwardSelection, ForwardedLine, ForwardedRecord};
pub(crate) mod groups;
pub(crate) use directory::Contacts;
pub use directory::visibility::{ContactChange, ContactReview, ManagedContact, ManagedContacts};
pub use directory::{Inbox, SearchTargets};
pub use favorites::{
    FavoriteAttachmentRef, FavoriteCard, FavoriteLine, FavoritePage, FavoriteVersion,
};
mod permissions;
pub use permissions::{
    ContactAccess, PermissionAction, PermissionReview, PersonalPolicy, ReplyAccess,
};
mod protection;
pub use protection::Protection;
mod retention;
pub(crate) use retention::HistoryRetention;
pub use retention::HistoryStorage;
mod selection;
mod snapshot;
mod submissions;
pub use submissions::PendingSend;
pub(crate) use submissions::Submissions;
mod timeline;
mod unread;
use super::{MobileError, Result, profile::State};
use mesh_talk_core::{
    eventlog::EventId,
    node::{
        AccountDocumentDomain, AccountDocumentKey, DeliveryStatus, DocumentConversation,
        DocumentVersion, MessageDestination, MessageProtection, NodeError, OutgoingMessageRequest,
    },
};
use std::collections::BTreeMap;
pub use timeline::{MessageMatches, MessageWindow};
use tokio::runtime::Runtime;
pub(crate) use unread::Reads;

const MAX_TEXT: usize = 8 * 1024;

// A share is confirmed separately. It never owns the composer, a reply
// target, or a prior ambiguous submission waiting in the conversation.
pub(crate) enum TextOrigin {
    Composer {
        reply_to: Option<String>,
        expires_at_ms: Option<u64>,
        protection: Option<Protection>,
    },
    Share,
}

#[derive(uniffi::Record)]
pub struct Person {
    pub account_id: String,
    pub name: String,
    pub original_name: String,
    pub label: Option<ContactLabel>,
    pub nearby: bool,
    pub has_draft: bool,
    pub has_pending_send: bool,
    pub unread: u32,
    pub first_unread: Option<String>,
    pub draft_preview: Option<String>,
    pub has_history: bool,
}

#[derive(uniffi::Record)]
pub struct Message {
    pub author: Option<String>,
    pub id: String,
    pub text: String,
    pub mine: bool,
    pub sent_at_ms: u64,
    pub confirmed: bool,
    pub reply_to: Option<String>,
    pub unavailable: bool,
    pub recalled: bool,
    pub unread: bool,
    pub expires_in_ms: Option<u64>,
    pub forwarded_count: u32,
    pub attachment: Option<attachments::FileCard>,
    pub in_custody: bool,
    pub protection: Option<Protection>,
    pub retained_for_ms: Option<u64>,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct Draft {
    pub text: String,
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub pending_request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_expires_at_ms: Option<u64>,
    #[serde(default)]
    pub protection: Option<Protection>,
}

// Keep text and protection compatible with the desktop draft reader.
impl Draft {
    fn read(bytes: &[u8], writer: &str, local: &str) -> Result<Self> {
        let mut stored: Self = serde_json::from_slice(bytes).map_err(unavailable)?;
        // The request receipt belongs to the submitting device's outbox.
        if writer != local || stored.pending_request.is_none() {
            stored.pending_request = None;
            stored.pending_expires_at_ms = None;
        }
        Ok(stored)
    }
}

fn unavailable<T>(_: T) -> MobileError {
    MobileError::Unavailable
}

fn decode(value: &str) -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes).map_err(|_| MobileError::InvalidInput)?;
    Ok(bytes)
}

fn key(account: &str) -> Result<AccountDocumentKey> {
    if account.len() != 32
        || !account
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(MobileError::InvalidInput);
    }
    Ok(AccountDocumentKey::Draft {
        conversation: DocumentConversation::Account(account.into()),
    })
}

impl State {
    pub fn history(&self, account: &str, limit: u32) -> Result<Vec<Message>> {
        key(account)?;
        if !(1..=160).contains(&limit) {
            return Err(MobileError::InvalidInput);
        }
        let rows = self
            .node
            .account_history(account, limit as usize)
            .map_err(unavailable)?;
        Ok(self.display_messages(&MessageDestination::Account(account.into()), rows))
    }

    pub fn draft(&mut self, account: &str) -> Result<Draft> {
        let key = key(account)?;
        self.open_draft(account, key, MessageDestination::Account(account.into()))
    }

    fn open_draft(
        &mut self,
        account: &str,
        key: AccountDocumentKey,
        destination: MessageDestination,
    ) -> Result<Draft> {
        let Some(doc) = self.node.account_document(&key).map_err(unavailable)? else {
            let version = self
                .node
                .account_document_meta(&key)
                .filter(|m| m.tombstone)
                .map(|m| m.version());
            self.draft_base = Some((account.into(), version));
            return Ok(Draft::default());
        };
        let mut stored = Draft::read(doc.payload(), &doc.meta.writer_device, &self.node.user_id())?;
        self.draft_base = Some((account.into(), Some(doc.meta.version())));
        if let Some(id) = &stored.pending_request {
            let accepted = match destination {
                MessageDestination::Account(_) => self
                    .node
                    .message_request_receipt(&decode(id)?)
                    .is_some_and(|(dest, _)| dest == destination),
                MessageDestination::Channel(group) => self.group_text_accepted(group, id)?,
            };
            if accepted {
                self.clear(account, key, doc.meta.version())?;
                return Ok(Draft::default());
            }
            // Unadmitted group text stays editable. Never replay an
            // operation solely because a synchronized document names it.
            if matches!(destination, MessageDestination::Channel(_)) {
                stored.pending_request = None;
                stored.pending_expires_at_ms = None;
            }
        }
        Ok(stored)
    }

    // One visible composer. Never replace a sibling edit with the version
    // observed at save time when the user edited an older document.
    fn draft_version(
        &self,
        account: &str,
        key: &AccountDocumentKey,
    ) -> Result<Option<DocumentVersion>> {
        let current = self.node.account_document_meta(key).map(|m| m.version());
        if let Some((selected, base)) = &self.draft_base
            && selected == account
            && *base != current
        {
            return Err(MobileError::Conflict);
        }
        Ok(current)
    }

    fn clear(
        &mut self,
        account: &str,
        key: AccountDocumentKey,
        version: DocumentVersion,
    ) -> Result<()> {
        let meta = self
            .node
            .remove_account_document_if(key, Some(version), |commit| commit())
            .map_err(unavailable)?;
        self.draft_base = Some((account.into(), Some(meta.version())));
        Ok(())
    }

    fn store(
        &mut self,
        account: &str,
        key: AccountDocumentKey,
        draft: Draft,
    ) -> Result<DocumentVersion> {
        if draft.text.len() > MAX_TEXT {
            return Err(MobileError::InvalidInput);
        }
        if let Some(id) = &draft.reply_to {
            decode(id)?;
        }
        let version = self.draft_version(account, &key)?;
        let bytes = serde_json::to_vec(&draft).map_err(unavailable)?;
        let meta = self
            .node
            .put_account_document_if(key, bytes, version, |commit| commit())
            .map_err(unavailable)?;
        self.draft_base = Some((account.into(), Some(meta.version())));
        Ok(meta.version())
    }

    pub fn save_draft(
        &mut self,
        account: &str,
        text: String,
        reply_to: Option<String>,
    ) -> Result<()> {
        self.save_conversation_draft(account, key(account)?, text, reply_to, None)
    }

    fn save_conversation_draft(
        &mut self,
        account: &str,
        key: AccountDocumentKey,
        text: String,
        reply_to: Option<String>,
        protection: Option<Protection>,
    ) -> Result<()> {
        let expected = self.draft_version(account, &key)?;
        if let Some(doc) = self.node.account_document(&key).map_err(unavailable)? {
            let previous =
                Draft::read(doc.payload(), &doc.meta.writer_device, &self.node.user_id())?;
            if previous.text == text
                && previous.reply_to == reply_to
                && previous.protection == protection
                && previous.pending_request.is_none()
            {
                return Ok(());
            }
        }
        self.draft_base = Some((account.into(), expected.clone()));
        if text.is_empty() && reply_to.is_none() {
            if let Some(meta) = self
                .node
                .account_document_meta(&key)
                .filter(|m| !m.tombstone)
            {
                if expected != Some(meta.version()) {
                    return Err(MobileError::Conflict);
                }
                self.clear(account, key, meta.version())?;
            }
        } else {
            self.store(
                account,
                key,
                Draft {
                    text,
                    reply_to,
                    protection,
                    ..Draft::default()
                },
            )?;
        }
        Ok(())
    }

    pub fn send(
        &mut self,
        runtime: &Runtime,
        account: String,
        text: String,
        origin: TextOrigin,
        request_id: String,
    ) -> Result<String> {
        key(&account)?;
        let notes = account == self.node.account_id();
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return Err(MobileError::InvalidInput);
        }
        let (reply_to, expires_at_ms, protection) = match &origin {
            TextOrigin::Composer {
                reply_to,
                expires_at_ms,
                protection,
            } => (reply_to.as_deref(), *expires_at_ms, *protection),
            TextOrigin::Share => {
                self.local_operation(&request_id)?;
                (None, None, None)
            }
        };
        let parent = reply_to.map(decode).transpose()?.map(EventId::new);
        let request = OutgoingMessageRequest {
            request_id: decode(&request_id)?,
            destination: MessageDestination::Account(account.clone()),
            text: text.as_bytes().to_vec(),
            reply_to: parent,
            expires_at_ms,
            body: protection.map(|mode| {
                mesh_talk_core::node::MessageBody::protected(
                    text.as_bytes().to_vec(),
                    parent,
                    mode.into(),
                )
                .encode()
            }),
        };
        let mut protected_version = None;
        if self
            .node
            .message_request_receipt(&request.request_id)
            .is_none()
        {
            match origin {
                TextOrigin::Composer { .. } => {
                    if let Some(mode) = protection {
                        protected_version = Some(self.stage_protected(
                            &account,
                            Draft {
                                text,
                                reply_to: reply_to.map(str::to_owned),
                                pending_request: Some(request_id.clone()),
                                pending_expires_at_ms: expires_at_ms,
                                protection: Some(mode),
                            },
                        )?);
                    } else {
                        self.prepare_text(&account, &text, reply_to, &request_id, expires_at_ms)?;
                    }
                    if !notes && self.lan.is_none() {
                        self.offline_routes()?;
                    }
                }
                TextOrigin::Share => {
                    self.forward_target(account.clone())?;
                }
            }
        }
        let accepted = runtime
            .block_on(
                self.node
                    .enqueue_message_once_if(&request, |commit| commit()),
            )
            .map_err(|err| match err {
                NodeError::RequestConflict => MobileError::Conflict,
                _ => MobileError::Unavailable,
            })?;
        // Admission is durable. A failed draft cleanup must never report that
        // the send failed: the next read resolves this exact request again.
        if let Some(version) = protected_version {
            let _ = self.clear(&account, key(&account)?, version);
        } else if matches!(
            origin,
            TextOrigin::Composer {
                protection: None,
                ..
            }
        ) {
            let _ = self.finish_text(&account, &request_id);
        }
        if !accepted.duplicate {
            self.refresh_sent_contact(account);
        }
        if !accepted.duplicate
            && let Ok(permit) = self.flush_slots.clone().try_acquire_owned()
            && let Some(participant) = self.lan.as_mut()
        {
            let node = self.node.clone();
            participant.register_host_task(runtime.spawn(async move {
                let _permit = permit;
                node.flush_accepted_message(&request.destination, accepted.message_id)
                    .await;
            }));
        }
        Ok(hex::encode(accepted.message_id.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sibling_draft_carries_text_but_no_authority_to_retry_the_send() {
        let bytes = br#"{"text":"Shared","pending_request":"local-id","pending_expires_at_ms":42,"protection":"click"}"#;
        let remote = Draft::read(bytes, "desktop", "phone").unwrap();
        assert_eq!(remote.text, "Shared");
        assert_eq!(remote.protection, Some(Protection::Click));
        assert_eq!(remote.pending_expires_at_ms, None);
        assert!(remote.pending_request.is_none());
        assert!(
            Draft::read(bytes, "phone", "phone")
                .unwrap()
                .pending_request
                .is_some()
        );
    }
}
