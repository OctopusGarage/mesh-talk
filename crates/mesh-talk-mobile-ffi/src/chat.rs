//! Read projections are disposable. The core account document, outgoing
//! request record and history remain authoritative after process death.
use super::{MobileError, Result, profile::State};
use mesh_talk_core::{
    eventlog::EventId,
    node::{
        AccountDocumentDomain, AccountDocumentKey, DeliveryStatus, DocumentConversation,
        DocumentVersion, MessageDestination, MessageProtection, NodeError, OutgoingMessageRequest,
    },
};
use std::collections::BTreeMap;
use tokio::runtime::Runtime;

const MAX_TEXT: usize = 8 * 1024;
const MAX_PEOPLE: usize = 128;

#[derive(uniffi::Record)]
pub struct Inbox {
    pub people: Vec<Person>,
    pub more: bool,
}

#[derive(uniffi::Record)]
pub struct Person {
    pub account_id: String,
    pub name: String,
    pub nearby: bool,
    pub has_draft: bool,
    pub has_history: bool,
}

#[derive(uniffi::Record)]
pub struct Message {
    pub id: String,
    pub text: String,
    pub mine: bool,
    pub sent_at_ms: u64,
    pub confirmed: bool,
    pub reply_to: Option<String>,
    pub unavailable: bool,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct Draft {
    pub text: String,
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub pending_request: Option<String>,
}

// Keep the native account draft format compatible with the desktop reader.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredDraft {
    #[serde(flatten)]
    draft: Draft,
    protection: Option<MessageProtection>,
}

impl StoredDraft {
    fn read(bytes: &[u8], writer: &str, local: &str) -> Result<Self> {
        let mut stored: Self = serde_json::from_slice(bytes).map_err(unavailable)?;
        if stored.protection.is_some() {
            return Err(MobileError::Unavailable);
        }
        // The request receipt belongs to the submitting device's outbox.
        if writer != local {
            stored.draft.pending_request = None;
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
    pub fn people(&mut self) -> Result<Vec<Person>> {
        let mut by_account = BTreeMap::<String, Person>::new();
        let own = self.node.account_id();
        if self.lan.is_some() {
            let mut peers = self.node.cached_peer_snapshot().map_err(unavailable)?;
            peers.sort_by_key(|peer| peer.last_seen);
            for peer in peers {
                let Some(id) = peer.account_id.filter(|id| id != &own && !peer.post_office) else {
                    continue;
                };
                // Remember verified names separately from current presence.
                // Core deduplicates device observations across roster wakes.
                self.names
                    .record_peer_name(&peer.public.user_id(), Some(&id), &peer.name)
                    .map_err(unavailable)?;
                by_account.insert(
                    id.clone(),
                    Person {
                        name: self.names.name_for_account(&id).unwrap_or(peer.name),
                        account_id: id,
                        nearby: true,
                        has_draft: false,
                        has_history: false,
                    },
                );
            }
        }
        let include = |id: String| {
            let name = self
                .node
                .account_display_name(&id)
                .map_err(unavailable)?
                .or_else(|| self.names.name_for_account(&id))
                .unwrap_or_else(|| id[..8].to_string());
            Ok::<_, MobileError>(Person {
                account_id: id,
                name,
                nearby: false,
                has_draft: false,
                has_history: false,
            })
        };
        // A roster wake or keystroke must not re-enumerate unchanged history.
        // Sample before the query so a concurrent commit invalidates this view.
        let revision = self.node.account_history_revision();
        if self.history_contacts.as_ref().map(|(r, _)| *r) != Some(revision) {
            let ids = self
                .node
                .known_account_ids()
                .map_err(unavailable)?
                .into_iter()
                .filter(|id| *id != own && key(id).is_ok())
                .take(MAX_PEOPLE)
                .collect();
            self.history_contacts = Some((revision, ids));
        }
        for id in self.history_contacts.iter().flat_map(|(_, ids)| ids) {
            if let Some(person) = by_account.get_mut(id) {
                person.has_history = true;
            } else {
                let mut person = include(id.clone())?;
                person.has_history = true;
                by_account.insert(id.clone(), person);
            }
        }
        by_account.insert(
            own.clone(),
            Person {
                name: "Message Yourself".into(),
                account_id: own.clone(),
                nearby: false,
                has_history: false,
                has_draft: false,
            },
        );
        let mut after = None;
        for _ in 0..2 {
            let page = self
                .node
                .account_documents(AccountDocumentDomain::Draft, after.as_ref(), 64)
                .map_err(unavailable)?;
            for meta in page.items {
                if meta.tombstone {
                    continue;
                }
                let AccountDocumentKey::Draft {
                    conversation: DocumentConversation::Account(id),
                } = meta.key
                else {
                    continue;
                };
                if key(&id).is_err() {
                    continue;
                }
                if let Some(person) = by_account.get_mut(&id) {
                    person.has_draft = true;
                } else {
                    let mut person = include(id.clone())?;
                    person.has_draft = true;
                    by_account.insert(id, person);
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        let mut rows: Vec<_> = by_account.into_values().collect();
        rows.sort_by(|a, b| {
            (b.account_id == own)
                .cmp(&(a.account_id == own))
                .then(b.nearby.cmp(&a.nearby))
                .then(a.name.cmp(&b.name))
        });
        rows.truncate(MAX_PEOPLE);
        Ok(rows)
    }

    pub fn history(&self, account: &str, limit: u32) -> Result<Vec<Message>> {
        key(account)?;
        if !(1..=160).contains(&limit) {
            return Err(MobileError::InvalidInput);
        }
        let rows = self
            .node
            .account_history(account, limit as usize)
            .map_err(unavailable)?;
        Ok(rows
            .into_iter()
            .map(|entry| {
                let unavailable = entry.recalled
                    || entry.protection.is_some()
                    || entry.file.is_some()
                    || entry.forwarded.is_some()
                    || entry.text.len() > MAX_TEXT;
                Message {
                    id: hex::encode(entry.id.as_bytes()),
                    mine: entry.from_me,
                    text: if unavailable {
                        String::new()
                    } else {
                        String::from_utf8_lossy(&entry.text).into_owned()
                    },
                    reply_to: entry.reply_to.map(|id| hex::encode(id.as_bytes())),
                    sent_at_ms: entry.wall_clock,
                    confirmed: entry.from_me
                        && self.node.delivery_status(entry.id) == Some(DeliveryStatus::Delivered),
                    unavailable,
                }
            })
            .collect())
    }

    pub fn draft(&mut self, account: &str) -> Result<Draft> {
        let key = key(account)?;
        let Some(doc) = self.node.account_document(&key).map_err(unavailable)? else {
            let version = self
                .node
                .account_document_meta(&key)
                .filter(|m| m.tombstone)
                .map(|m| m.version());
            self.draft_base = Some((account.into(), version));
            return Ok(Draft::default());
        };
        let stored =
            StoredDraft::read(doc.payload(), &doc.meta.writer_device, &self.node.user_id())?;
        self.draft_base = Some((account.into(), Some(doc.meta.version())));
        if let Some(id) = &stored.draft.pending_request
            && let Some((dest, _)) = self.node.message_request_receipt(&decode(id)?)
            && dest == MessageDestination::Account(account.into())
        {
            self.clear(account, key, doc.meta.version())?;
            return Ok(Draft::default());
        }
        Ok(stored.draft)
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
        let bytes = serde_json::to_vec(&StoredDraft {
            draft,
            protection: None,
        })
        .map_err(unavailable)?;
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
        let key = key(account)?;
        let expected = self.draft_version(account, &key)?;
        if let Some(doc) = self.node.account_document(&key).map_err(unavailable)? {
            let previous =
                StoredDraft::read(doc.payload(), &doc.meta.writer_device, &self.node.user_id())?
                    .draft;
            if previous.text == text && previous.reply_to == reply_to {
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
                    pending_request: None,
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
        reply_to: Option<String>,
        request_id: String,
    ) -> Result<String> {
        let key = key(&account)?;
        let notes = account == self.node.account_id();
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return Err(MobileError::InvalidInput);
        }
        let request = OutgoingMessageRequest {
            request_id: decode(&request_id)?,
            destination: MessageDestination::Account(account.clone()),
            text: text.as_bytes().to_vec(),
            reply_to: reply_to
                .as_deref()
                .map(decode)
                .transpose()?
                .map(EventId::new),
            expires_at_ms: None,
            body: None,
        };
        if !notes && self.lan.is_none() {
            return Err(MobileError::Network);
        }
        let pending = if self
            .node
            .message_request_receipt(&request.request_id)
            .is_some()
        {
            None // Let core validate the original payload, without replacing a later draft.
        } else {
            if !notes
                && !self
                    .people()?
                    .iter()
                    .any(|p| p.account_id == account && (p.nearby || p.has_history))
            {
                return Err(MobileError::Unavailable);
            }
            Some(self.store(
                &account,
                key.clone(),
                Draft {
                    text,
                    reply_to,
                    pending_request: Some(request_id),
                },
            )?)
        };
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
        if let Some(version) = pending {
            let _ = self.clear(&account, key, version);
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
        let bytes = br#"{"text":"Shared","pending_request":"local-id"}"#;
        let remote = StoredDraft::read(bytes, "desktop", "phone").unwrap().draft;
        assert_eq!(remote.text, "Shared");
        assert!(remote.pending_request.is_none());
        assert!(
            StoredDraft::read(bytes, "phone", "phone")
                .unwrap()
                .draft
                .pending_request
                .is_some()
        );
    }
}
