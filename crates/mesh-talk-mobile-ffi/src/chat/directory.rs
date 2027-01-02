//! Keep one metadata index per active profile. Only visible contacts and
//! the open conversation need their display names resolved.
use super::*;
use crate::MobileSession;
use std::collections::BTreeSet;

pub(super) mod visibility;

const PAGE: usize = 48;

#[derive(Default, uniffi::Record)]
pub struct Inbox {
    pub people: Vec<Person>,
    pub selected: Option<Person>,
    /// An ordinary offline peer may be absent too. Only an explicit
    /// visibility choice invalidates the open conversation.
    pub selected_excluded: bool,
    pub previous: Option<String>,
    pub next: Option<String>,
    pub start: u32,
    pub total: u32,
    pub has_nearby: bool,
    pub unread_full: bool,
    pub new_alerts: Vec<String>,
    pub active_alerts: Vec<String>,
    pub call_signals: Vec<IncomingCallSignal>,
    pub voice_signals: Vec<IncomingVoiceSignal>,
    pub favorite_revision: u64,
    pub more: bool,
}

#[derive(Default)]
pub(crate) struct Contacts {
    calls: mesh_talk_core::node::CallActivity,
    labels: contacts::Labels,
    visibility: visibility::Visibility,
    history: Option<(u64, BTreeMap<String, u64>)>,
    drafts: Option<([u8; 32], BTreeSet<String>)>,
    previews: BTreeMap<String, (DocumentVersion, Option<String>)>,
}

impl State {
    pub(super) fn invalidate_chat_history(&mut self) {
        self.contacts.history = None;
        if let Some(reads) = &mut self.reads {
            reads.invalidate_retention();
        }
    }

    // The history revision covers incoming and replicated changes. The
    // submitting host already knows the exact outgoing conversation.
    pub(super) fn refresh_sent_contact(&mut self, account: String) {
        let Some((revision, history)) = self.contacts.history.as_mut() else {
            return;
        };
        if *revision != self.node.account_history_revision() || account == self.node.account_id() {
            return;
        }
        if let Ok(clocks) = self
            .node
            .account_activity_ms(std::slice::from_ref(&account))
            && let Some(&clock) = clocks.first()
            && clock > 0
        {
            history.insert(account, clock);
        } else {
            // Acceptance is already durable. Retry an uncertain projection on
            // the next directory read without reporting a failed send.
            self.contacts.history = None;
        }
    }

    fn history_contacts(&mut self) -> Result<&BTreeMap<String, u64>> {
        // Sample before enumeration. A racing commit invalidates this
        // snapshot on the next wake, even if it arrived mid-read.
        let revision = self.node.account_history_revision();
        if self.contacts.history.as_ref().map(|(r, _)| *r) != Some(revision) {
            let ids: Vec<_> = self
                .node
                .known_account_ids()
                .map_err(unavailable)?
                .into_iter()
                .filter(|id| key(id).is_ok())
                .collect();
            let mut activity = BTreeMap::new();
            for chunk in ids.chunks(128) {
                let clocks = self.node.account_activity_ms(chunk).map_err(unavailable)?;
                activity.extend(chunk.iter().cloned().zip(clocks));
            }
            self.contacts.history = Some((revision, activity));
        }
        Ok(&self.contacts.history.as_ref().expect("initialized above").1)
    }

    fn index_drafts(&mut self) -> Result<()> {
        let mut page = self
            .node
            .account_documents(AccountDocumentDomain::Draft, None, 64)
            .map_err(unavailable)?;
        let digest = page.digest;
        if digest != [0; 32]
            && self
                .contacts
                .drafts
                .as_ref()
                .is_some_and(|(cached, _)| *cached == digest)
        {
            return Ok(());
        }
        let mut ids = BTreeSet::new();
        loop {
            if page.digest != digest {
                // Do not cache an incomplete generation under a valid digest.
                self.contacts.drafts = None;
                return Err(MobileError::Conflict);
            }
            for meta in page.items {
                if !meta.tombstone
                    && let AccountDocumentKey::Draft {
                        conversation: DocumentConversation::Account(id),
                    } = meta.key
                    && key(&id).is_ok()
                {
                    ids.insert(id);
                }
            }
            let Some(after) = page.next else { break };
            page = self
                .node
                .account_documents(AccountDocumentDomain::Draft, Some(&after), 64)
                .map_err(unavailable)?;
        }
        self.contacts.drafts = Some((digest, ids));
        Ok(())
    }

    fn nearby(&self) -> Result<BTreeMap<String, String>> {
        let mut by_account = BTreeMap::new();
        if self.lan.is_some() {
            let own = self.node.account_id();
            let mut peers = self.node.cached_peer_snapshot().map_err(unavailable)?;
            peers.sort_by_key(|peer| peer.last_seen);
            for peer in peers {
                if let Some(id) = peer
                    .account_id
                    .filter(|id| id != &own && !peer.post_office && key(id).is_ok())
                {
                    by_account.insert(id, peer.name);
                }
            }
        }
        Ok(by_account)
    }

    pub(super) fn known_recipient(&mut self, id: &str) -> Result<bool> {
        Ok(!self.contact_excluded(id)?
            && (self.history_contacts()?.contains_key(id) || self.nearby()?.contains_key(id)))
    }

    pub(super) fn listed_contact(&mut self, id: &str) -> Result<bool> {
        if self.contact_excluded(id)? {
            return Ok(false);
        }
        self.node.refresh_call_activity(&mut self.contacts.calls);
        if self.contacts.calls.clocks().contains_key(id)
            || self.history_contacts()?.contains_key(id)
            || self.nearby()?.contains_key(id)
            || self.pending_contacts()?.contains(id)
        {
            return Ok(true);
        }
        self.index_drafts()?;
        Ok(self
            .contacts
            .drafts
            .as_ref()
            .is_some_and(|(_, ids)| ids.contains(id)))
    }

    // Opening the composer changes its compare-and-swap base. Never do that
    // while projecting the list, even when a newer draft has arrived.
    fn preview(&self, id: &str) -> Option<(DocumentVersion, Option<String>)> {
        let key = key(id).ok()?;
        let meta = self.node.account_document_meta(&key)?;
        if meta.tombstone || meta.content_len as usize > MAX_TEXT * 6 + 512 {
            return None;
        }
        let version = meta.version();
        if let Some(cached) = self.contacts.previews.get(id)
            && cached.0 == version
        {
            return Some(cached.clone());
        }
        let doc = self.node.account_document(&key).ok()??;
        if doc.meta.version() != version {
            return None;
        }
        let preview = Draft::read(doc.payload(), &doc.meta.writer_device, &self.node.user_id())
            .ok()
            .and_then(|draft| {
                if draft.protection.is_some() {
                    return None;
                }
                let text = draft.text.trim();
                if text.is_empty() || text.len() > MAX_TEXT || draft.pending_request.is_some() {
                    return None;
                }
                Some(
                    text.chars()
                        .take(96)
                        .map(|c| if c.is_control() { ' ' } else { c })
                        .collect(),
                )
            });
        Some((version, preview))
    }

    pub(super) fn reference_person(&mut self, id: &str) -> Result<Person> {
        self.contacts.labels.refresh(&self.node);
        self.person(
            id,
            &self.node.account_id(),
            &self.nearby()?,
            &BTreeSet::new(),
            true,
        )
    }

    pub(super) fn reference_names<'a>(
        &mut self,
        ids: impl Iterator<Item = &'a str>,
    ) -> Result<BTreeMap<String, String>> {
        let ids = ids.collect::<BTreeSet<_>>();
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        self.contacts.labels.refresh(&self.node);
        let nearby = self.nearby()?;
        let own = self.node.account_id();
        ids.into_iter()
            .map(|id| Ok((id.to_owned(), self.contact_name(id, &own, &nearby)?.0)))
            .collect()
    }

    fn contact_name(
        &self,
        id: &str,
        own: &str,
        nearby: &BTreeMap<String, String>,
    ) -> Result<(String, String, Option<ContactLabel>)> {
        let original_name = if id == own {
            "Message Yourself".to_owned()
        } else if let Some(name) = nearby.get(id) {
            name.clone()
        } else {
            self.node
                .account_display_name(id)
                .map_err(unavailable)?
                .or_else(|| self.names.lock().ok()?.name_for_account(id))
                .unwrap_or_else(|| id[..8].to_owned())
        };
        let label = if id == own {
            None
        } else {
            self.contacts.labels.get(id)
        };
        let name = label
            .as_ref()
            .and_then(|label| label.alias.clone())
            .unwrap_or_else(|| original_name.clone());
        Ok((name, original_name, label))
    }

    fn person(
        &self,
        id: &str,
        own: &str,
        nearby: &BTreeMap<String, String>,
        pending: &BTreeSet<String>,
        search: bool,
    ) -> Result<Person> {
        let (name, original_name, label) = self.contact_name(id, own, nearby)?;
        let (unread, first_unread) = self.read_summary(id);
        Ok::<_, MobileError>(Person {
            unread,
            first_unread,
            account_id: id.to_string(),
            name,
            original_name,
            label,
            nearby: nearby.contains_key(id),
            has_history: self.contacts.calls.clocks().contains_key(id)
                || self
                    .contacts
                    .history
                    .as_ref()
                    .is_some_and(|(_, rows)| rows.contains_key(id)),
            has_draft: !search
                && self
                    .contacts
                    .drafts
                    .as_ref()
                    .is_some_and(|(_, ids)| ids.contains(id)),
            has_pending_send: !search && pending.contains(id),
            draft_preview: None,
        })
    }

    fn search_targets(&mut self, first: Option<String>, contacts: bool) -> Result<SearchTargets> {
        self.load_visibility()?;
        self.history_contacts()?;
        self.contacts.labels.refresh(&self.node);
        let own = self.node.account_id();
        let nearby = self.nearby()?;
        let start = match first {
            Some(id) => {
                key(&id)?;
                id
            }
            None => String::new(),
        };
        let mut ids = Vec::with_capacity(PAGE + 1);
        let pending = if contacts {
            self.node.refresh_call_activity(&mut self.contacts.calls);
            self.index_drafts()?;
            self.pending_contacts()?
        } else {
            if start.is_empty() {
                ids.push(own.clone());
            }
            BTreeSet::new()
        };
        // The smallest page of a union is contained in the smallest page
        // of each input. Resolve names only after merging and deduplicating.
        let take = PAGE + 1 - ids.len();
        let eligible = |id: &&String| **id != own && !self.contacts.visibility.excludes(id);
        let history = &self.contacts.history.as_ref().expect("history loaded").1;
        let mut candidates: BTreeSet<&String> = history
            .range(start.clone()..)
            .map(|(id, _)| id)
            .filter(eligible)
            .take(take)
            .collect();
        if contacts {
            let drafts = &self.contacts.drafts.as_ref().expect("drafts loaded").1;
            for index in [drafts, &pending] {
                candidates.extend(index.range(start.clone()..).filter(eligible).take(take));
            }
            candidates.extend(
                self.contacts
                    .calls
                    .clocks()
                    .range(start.clone()..)
                    .map(|(id, _)| id)
                    .filter(eligible)
                    .take(take),
            );
            candidates.extend(
                nearby
                    .range(start..)
                    .map(|(id, _)| id)
                    .filter(eligible)
                    .take(take),
            );
        }
        ids.extend(candidates.into_iter().take(take).cloned());
        let next = (ids.len() > PAGE).then(|| ids.pop().unwrap());
        let none = BTreeSet::new();
        let people = ids
            .iter()
            .map(|id| self.person(id, &own, &nearby, &none, true))
            .collect::<Result<Vec<_>>>()?;
        Ok(SearchTargets { people, next })
    }

    // Alert projection follows people() under the same session guard.
    pub(super) fn excluded_from_inbox(&self, id: &str) -> bool {
        self.contacts.visibility.excludes(id)
    }

    pub(crate) fn people(
        &mut self,
        nearby_only: bool,
        first: Option<String>,
        selected: Option<String>,
    ) -> Result<Inbox> {
        for id in first.iter().chain(&selected) {
            key(id)?;
        }
        let own = self.node.account_id();
        self.load_visibility()?;
        let nearby = self.nearby()?;
        self.history_contacts()?;
        self.node.refresh_call_activity(&mut self.contacts.calls);
        self.index_drafts()?;
        self.contacts.labels.refresh(&self.node);
        let pending = self.pending_contacts()?;
        let history = &self.contacts.history.as_ref().expect("history loaded").1;
        let calls = self.contacts.calls.clocks();
        let drafts = &self.contacts.drafts.as_ref().expect("drafts loaded").1;
        let person = |id: &str| self.person(id, &own, &nearby, &pending, false);
        // Names and presence can change at any moment. Cursors use account
        // IDs, and chats always have the local account at the beginning.
        let ids: Vec<&String> = if nearby_only {
            nearby
                .keys()
                .filter(|id| !self.contacts.visibility.excludes(id))
                .collect()
        } else {
            let mut chats: Vec<_> = history
                .keys()
                .chain(calls.keys())
                .chain(drafts)
                .chain(&pending)
                .filter(|id| **id != own && !self.contacts.visibility.excludes(id))
                .collect();
            chats.sort_unstable_by_key(|id| {
                (
                    !self.contacts.labels.pinned(id),
                    std::cmp::Reverse(history.get(*id).max(calls.get(*id)).copied().unwrap_or(0)),
                    *id,
                )
            });
            chats.dedup();
            std::iter::once(&own).chain(chats).collect()
        };
        // A changed clock can move the cursor. Preserve the account if it
        // survives and return to the first page if it disappears.
        let start = first
            .as_ref()
            .and_then(|id| ids.iter().position(|row| *row == id))
            .unwrap_or(0);
        let mut people = ids
            .iter()
            .skip(start)
            .take(PAGE)
            .map(|id| person(id))
            .collect::<Result<Vec<_>>>()?;
        let selected_excluded = selected
            .as_ref()
            .is_some_and(|id| self.contacts.visibility.excludes(id));
        let selected = selected
            .filter(|_| !selected_excluded)
            .filter(|id| {
                id == &own
                    || history.contains_key(id)
                    || calls.contains_key(id)
                    || drafts.contains(id)
                    || pending.contains(id)
                    || nearby.contains_key(id)
            })
            .map(|id| person(&id))
            .transpose()?;
        let mut previews = BTreeMap::new();
        for row in &mut people {
            if !nearby_only
                && row.has_draft
                && let Some(preview) = self.preview(&row.account_id)
            {
                row.draft_preview = preview.1.clone();
                previews.insert(row.account_id.clone(), preview);
            }
        }
        self.contacts.previews = previews;
        Ok(Inbox {
            people,
            selected,
            selected_excluded,
            previous: (start > 0).then(|| ids[start.saturating_sub(PAGE)].clone()),
            next: ids.get(start + PAGE).map(|id| (*id).clone()),
            start: start as u32,
            total: ids.len() as u32,
            has_nearby: !nearby.is_empty(),
            unread_full: false,
            new_alerts: Vec::new(),
            active_alerts: Vec::new(),
            call_signals: Vec::new(),
            voice_signals: Vec::new(),
            favorite_revision: *self.favorites.borrow(),
            more: false,
        })
    }
}

#[derive(uniffi::Record)]
pub struct SearchTargets {
    pub people: Vec<Person>,
    pub next: Option<String>,
}

#[uniffi::export]
impl MobileSession {
    /// A stable key page, independent of changing chat activity. Reading
    /// search targets never acknowledges or materializes a reception page.
    pub fn search_targets(&self, first: Option<String>) -> Result<SearchTargets> {
        self.access(|s, _| s.search_targets(first, false))
    }

    /// Include contacts without messages, but never expose a draft or
    /// turn a search result into a delivery route.
    pub fn contact_targets(&self, first: Option<String>) -> Result<SearchTargets> {
        self.access(|s, _| s.search_targets(first, true))
    }

    /// Keep a single reception cursor even while the activity is covered.
    pub fn notification_inbox(&self) -> Result<Inbox> {
        self.access(|s, _| {
            if s.lan.is_none() || s.alerts.is_none() {
                return Err(MobileError::Unavailable);
            }
            s.refresh(|s| {
                s.load_visibility()?;
                Ok(Inbox::default())
            })
        })
    }

    /// A still-unread hint can resolve to a person or an active group (None).
    /// All unavailable, stale or unrecognized destinations fail closed.
    pub fn notification_target(&self, chat: String) -> Result<Option<Person>> {
        self.access(|s, _| {
            if s.lan.is_none() || !s.current_alert(&chat) {
                return Err(MobileError::Unavailable);
            }
            if chat.len() == 64 {
                s.active_group(&chat)?;
                return Ok(None);
            }
            if chat.len() != 32 || s.contact_excluded(&chat)? {
                return Err(MobileError::Unavailable);
            }
            s.reference_person(&chat).map(Some)
        })
    }

    pub fn inbox_page(
        &self,
        nearby: bool,
        first: Option<String>,
        selected: Option<String>,
    ) -> Result<Inbox> {
        self.access(|s, _| s.refresh(|s| s.people(nearby, first, selected)))
    }
}
