//! Full-text search over retained DM and channel plaintext. Candidate selection
//! uses verified peer proofs and durable account history; routing remains separate.

use super::conversation::{account_conversation_id, dm_conversation_id};
use super::{HistoryEntry, MessageDestination, Node, SearchHit};
use crate::eventlog::event::{ConversationId, EventId};
use crate::identity::device::PublicIdentity;
use crate::node::NodeError;

const RECENT_HISTORY_LIMIT: usize = 2000;

/// The text a host currently displays for a canonical history row. Selecting
/// the body moves the existing bytes into a hit without making another copy.
pub enum SearchText {
    Body,
    Label(String),
}

/// Exact history identity, kept distinct from a result's display/account binding.
/// A missing ID is explicitly unavailable; it must never be resolved by text/time.
/// References do not authorize a later read; hosts must recheck owner and policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchReference {
    Account {
        account_id: String,
        message_id: Option<EventId>,
    },
    Channel {
        channel_id: ConversationId,
        message_id: Option<EventId>,
    },
    LegacyDevice {
        device_id: String,
        message_id: Option<EventId>,
    },
}

/// A presentation match and its canonical, conversation-scoped identity.
#[derive(Debug, Clone)]
pub struct ReferencedSearchHit {
    pub hit: SearchHit,
    pub reference: SearchReference,
    pub expires_at_ms: Option<u64>,
}

/// Exact context and the canonical position of its target in retained history.
/// Position metadata is descriptive and does not grant later read authority.
pub struct SearchContext {
    pub messages: Vec<super::HistoryEntry>,
    pub newer_entries: usize,
}

impl SearchContext {
    /// Maximum number of canonical neighbors projected on each side.
    pub const SIDE_LIMIT: usize = 25;
}

/// Matches from a recent canonical-history window in each eligible conversation.
/// This does not establish completeness over all retained or remote history.
#[derive(Debug, Clone)]
pub struct RecentSearchResults {
    pub hits: Vec<ReferencedSearchHit>,
    /// Window entries include files and recall tombstones, not just text matches.
    /// Ready canonical ranks select the window before transcript hydration.
    pub per_conversation_limit: usize,
}

impl Node {
    /// Search decrypted history across all known DMs + channels for `query`
    /// (case-insensitive substring). Empty/whitespace query → no hits.
    ///
    /// Scans the sent + received stores by reference without cloning their
    /// entry vectors. It resolves channel sent event IDs only when a matching
    /// channel has recalls; other searches skip the history log scan.
    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>, super::NodeError> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        const PER_CONV: usize = 2000;
        let mut hits: Vec<SearchHit> = Vec::new();

        for conversation in self.search_conversations()? {
            let scope = match &conversation.source {
                SearchSource::Account(account) => SearchScope::Account(account),
                SearchSource::Channel => SearchScope::Channel,
                SearchSource::LegacyDevice(_) => SearchScope::LegacyDm,
            };
            for line in self.scan_conversation(conversation.id, &q, PER_CONV, scope)? {
                hits.push(conversation.hit(line.from_me, line.who, line.text, line.wall_clock));
            }
        }
        hits.sort_by_key(|b| std::cmp::Reverse(b.wall_clock));
        Ok(hits)
    }

    /// Search the latest 2,000 canonical history entries per eligible conversation.
    /// Matching is case-insensitive substring search. Unlike [`Node::search`], this
    /// opt-in API uses history's logical deduplication, pending accepted records,
    /// recovered IDs and channel causal ordering. Files and recall tombstones use
    /// window slots; only visible text is matched. A zero sentinel becomes no ID.
    ///
    /// Canonical projection can prepare stale ranks before decoding the selected window.
    pub fn search_recent(&self, query: &str) -> Result<RecentSearchResults, super::NodeError> {
        self.search_recent_limited(query, usize::MAX)
    }

    /// The newest `limit` matches from the same canonical recent windows as
    /// [`Node::search_recent`]. Retains at most `limit` accumulated hits between
    /// conversations, plus the current conversation's 2,000-entry window.
    /// Each eligible conversation still selects its recent history window.
    pub fn search_recent_limited(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<RecentSearchResults, super::NodeError> {
        self.search_recent_in(
            query,
            limit,
            || self.search_conversations(),
            |_| Some(SearchText::Body),
        )
    }

    /// Search a single account conversation, including Message Yourself.
    /// Use the same coverage and ordering as global search without enumerating
    /// unrelated conversations or requiring the peer to be online.
    /// The presentation filter runs before matching and ranking so unsupported
    /// rows do not affect result counts, ordering or the truncation signal.
    pub fn search_recent_account_where(
        &self,
        account: &str,
        query: &str,
        limit: usize,
        visible: impl Fn(&super::HistoryEntry) -> bool,
    ) -> Result<RecentSearchResults, super::NodeError> {
        self.search_recent_conversation(
            &MessageDestination::Account(account.to_owned()),
            query,
            limit,
            |entry| visible(entry).then_some(SearchText::Body),
        )
    }

    /// Search just the selected group. The caller resolves display access
    /// and rechecks it before navigating to the returned reference.
    pub fn search_recent_channel_where(
        &self,
        channel: ConversationId,
        query: &str,
        limit: usize,
        visible: impl Fn(&super::HistoryEntry) -> bool,
    ) -> Result<RecentSearchResults, NodeError> {
        self.search_recent_conversation(
            &MessageDestination::Channel(channel),
            query,
            limit,
            |entry| visible(entry).then_some(SearchText::Body),
        )
    }

    /// Search one authorized conversation using its current presentation.
    /// Omit hidden rows with `None`. Derive labels from the supplied metadata
    /// only, without fetching attachments or consulting another transcript.
    /// The projection changes neither the selected window nor hit identity.
    pub fn search_recent_conversation(
        &self,
        destination: &MessageDestination,
        query: &str,
        limit: usize,
        project: impl Fn(&HistoryEntry) -> Option<SearchText>,
    ) -> Result<RecentSearchResults, NodeError> {
        self.search_recent_in(
            query,
            limit,
            || {
                Ok(vec![match destination {
                    MessageDestination::Account(account) => SearchConversation {
                        id: account_conversation_id(&self.account_id(), account),
                        target: account.clone(),
                        account_id: Some(account.clone()),
                        label: account.clone(),
                        source: SearchSource::Account(account.clone()),
                    },
                    MessageDestination::Channel(channel) => {
                        let target = hex::encode(channel.as_bytes());
                        SearchConversation {
                            id: *channel,
                            label: target.clone(),
                            target,
                            account_id: None,
                            source: SearchSource::Channel,
                        }
                    }
                }])
            },
            project,
        )
    }

    fn search_recent_in(
        &self,
        query: &str,
        limit: usize,
        conversations: impl FnOnce() -> Result<Vec<SearchConversation>, NodeError>,
        project: impl Fn(&HistoryEntry) -> Option<SearchText>,
    ) -> Result<RecentSearchResults, NodeError> {
        let q = query.trim().to_lowercase();
        let mut response = RecentSearchResults {
            hits: Vec::new(),
            per_conversation_limit: RECENT_HISTORY_LIMIT,
        };
        if q.is_empty() || limit == 0 {
            return Ok(response);
        }
        // The unlimited SDK path retains its stable sort. A capped query keeps
        // only the best candidates and uses traversal order to break clock ties.
        let mut newest = (limit != usize::MAX).then(std::collections::BTreeMap::new);
        for (conversation_order, conversation) in conversations()?.into_iter().enumerate() {
            let history = match &conversation.source {
                SearchSource::Account(account) => {
                    self.account_history(account, RECENT_HISTORY_LIMIT)?
                }
                SearchSource::Channel => {
                    self.channel_history(conversation.id, RECENT_HISTORY_LIMIT)?
                }
                SearchSource::LegacyDevice(public) => {
                    self.dm_history(public, RECENT_HISTORY_LIMIT)?
                }
            };
            let chat_deadline = self
                .temporary_chat_info(conversation.id)?
                .map(|info| info.expires_at_ms);
            for (row_order, entry) in history.into_iter().rev().enumerate() {
                let rank = (
                    entry.wall_clock,
                    std::cmp::Reverse(conversation_order),
                    std::cmp::Reverse(row_order),
                );
                if newest.as_ref().is_some_and(|hits| {
                    hits.len() == limit
                        && hits
                            .first_key_value()
                            .is_some_and(|(worst, _)| rank <= *worst)
                }) {
                    continue;
                }
                if entry.recalled {
                    continue;
                }
                let text = match project(&entry) {
                    Some(SearchText::Body) => entry.text,
                    Some(SearchText::Label(label)) => label.into_bytes(),
                    None => continue,
                };
                if !String::from_utf8_lossy(&text).to_lowercase().contains(&q) {
                    continue;
                }
                let message_id = (entry.id != EventId::new([0; 32])).then_some(entry.id);
                let reference = match &conversation.source {
                    SearchSource::Account(account) => SearchReference::Account {
                        account_id: account.clone(),
                        message_id,
                    },
                    SearchSource::Channel => SearchReference::Channel {
                        channel_id: conversation.id,
                        message_id,
                    },
                    SearchSource::LegacyDevice(public) => SearchReference::LegacyDevice {
                        device_id: public.user_id(),
                        message_id,
                    },
                };
                let hit = ReferencedSearchHit {
                    hit: conversation.hit(entry.from_me, entry.who, text, entry.wall_clock),
                    reference,
                    expires_at_ms: entry.expires_at_ms.into_iter().chain(chat_deadline).min(),
                };
                if let Some(hits) = newest.as_mut() {
                    if hits.len() == limit {
                        hits.pop_first();
                    }
                    hits.insert(rank, hit);
                } else {
                    response.hits.push(hit);
                }
            }
        }
        if let Some(hits) = newest {
            response.hits = hits.into_values().rev().collect();
        } else {
            response
                .hits
                .sort_by_key(|hit| std::cmp::Reverse(hit.hit.wall_clock));
        }
        // Earlier conversations can expire while later ones are being read.
        let now = self.expiry_now();
        response
            .hits
            .retain(|hit| hit.expires_at_ms.is_none_or(|deadline| deadline > now));
        Ok(response)
    }

    /// Return protected image bytes only for an exact currently eligible retained message.
    /// Hosts must authorize every reveal before calling this method.
    pub fn protected_image_protection(
        &self,
        reference: &SearchReference,
    ) -> Result<Option<super::MessageProtection>, super::NodeError> {
        let Some(context) = self.reference_context(reference, true)? else {
            return Ok(None);
        };
        let Some(entry) = context.messages.into_iter().next() else {
            return Ok(None);
        };
        let (Some(protection), Some(file)) = (entry.protection, entry.file) else {
            return Ok(None);
        };
        if !file.media || !file.mime.starts_with("image/") || file.size > 16 * 1024 * 1024 {
            return Ok(None);
        }
        let Some(manifest) = self
            .files
            .lock()
            .expect("files lock")
            .manifest(file.file_conv)?
        else {
            return Ok(None);
        };
        Ok((manifest.protection() == Some(protection)
            && crate::node::media_store::automatic_inline_image(&manifest))
        .then_some(protection))
    }

    pub fn protected_image_content(
        &self,
        reference: &SearchReference,
    ) -> Result<Option<(super::MessageProtection, Vec<u8>)>, super::NodeError> {
        let Some(context) = self.reference_context(reference, true)? else {
            return Ok(None);
        };
        let Some(entry) = context.messages.into_iter().next() else {
            return Ok(None);
        };
        let (Some(protection), Some(file)) = (entry.protection, entry.file) else {
            return Ok(None);
        };
        if !file.media || !file.mime.starts_with("image/") || file.size > 16 * 1024 * 1024 {
            return Ok(None);
        }
        let Some(manifest) = self
            .files
            .lock()
            .expect("files lock")
            .manifest(file.file_conv)?
        else {
            return Ok(None);
        };
        if manifest.protection() != Some(protection)
            || !crate::node::media_store::automatic_inline_image(&manifest)
        {
            return Ok(None);
        }
        let bytes = match self.media.read(file.file_conv) {
            Some(bytes) => bytes,
            None => match self.read_file_internal(file.file_conv) {
                Ok(bytes) => bytes,
                Err(error @ super::NodeError::Log(_)) => return Err(error),
                Err(_) => return Ok(None),
            },
        };
        if bytes.len() as u64 != manifest.original_size()
            || crate::file::file_checksum(&bytes) != manifest.original_checksum()
            || !crate::node::media_store::raster_signature_matches(manifest.mime(), &bytes)
            || self.protected_image_protection(reference)? != Some(protection)
        {
            return Ok(None);
        }
        Ok(Some((protection, bytes)))
    }

    /// Explicit retained content lookup. Hosts must authorize each reveal before calling.
    pub fn protected_message_content(
        &self,
        reference: &SearchReference,
    ) -> Result<Option<(super::MessageProtection, Vec<u8>)>, super::NodeError> {
        let Some(context) = self.reference_context(reference, true)? else {
            return Ok(None);
        };
        Ok((|| {
            let id = match reference {
                SearchReference::Account { message_id, .. }
                | SearchReference::Channel { message_id, .. }
                | SearchReference::LegacyDevice { message_id, .. } => (*message_id)?,
            };
            let entry = context
                .messages
                .into_iter()
                .find(|entry| entry.id == id && !entry.recalled)?;
            if entry.file.is_some() {
                return None;
            }
            Some((entry.protection?, entry.text))
        })())
    }

    /// Resolve an exact reference against currently eligible canonical history.
    /// Returns at most 25 entries on each side, preserving canonical order. The
    /// retained projection scans identity/order metadata, then decodes only the
    /// context window. Scan time and metadata still scale with retained history.
    pub fn search_context(
        &self,
        reference: &SearchReference,
    ) -> Result<Option<SearchContext>, super::NodeError> {
        self.reference_context(reference, false)
    }

    /// Resolve a page of personal message markers in input order without reading
    /// neighboring bodies. Missing, protected or ineligible rows stay empty.
    /// A recall may return a tombstone, never the author's re-edit text.
    pub fn search_selected(
        &self,
        references: &[SearchReference],
    ) -> Result<Vec<Option<super::HistoryEntry>>, NodeError> {
        if references.len() > 20 {
            return Err(NodeError::InvalidInput("too many selected messages".into()));
        }
        let conversations = self.search_conversations()?;
        let own = self.account_id();
        let mut groups = std::collections::HashMap::new();
        for (index, reference) in references.iter().enumerate() {
            let (account, id) = match reference {
                SearchReference::Account {
                    account_id,
                    message_id: Some(id),
                } => (Some(account_id.as_str()), *id),
                SearchReference::Channel {
                    channel_id,
                    message_id: Some(id),
                } if !super::temporary::marked(*channel_id) => (None, *id),
                _ => continue,
            };
            if id.as_bytes() == &[0; 32] {
                continue;
            }
            let conversation = if account == Some(own.as_str()) {
                account_conversation_id(&own, &own)
            } else if let Some(found) = conversations.iter().find(|c| c.matches(reference)) {
                found.id
            } else {
                continue;
            };
            groups
                .entry((conversation, account))
                .or_insert_with(Vec::new)
                .push((index, id));
        }
        let mut result = vec![None; references.len()];
        for ((conversation, account), group) in groups {
            let ids: Vec<_> = group.iter().map(|(_, id)| *id).collect();
            let Some(context) = self.project_history(
                conversation,
                account,
                super::queries::HistorySelection::Selected(&ids),
            )?
            else {
                continue;
            };
            for mut entry in context.messages {
                if entry.protection.is_some() {
                    continue;
                }
                entry.recalled_text = None;
                for (index, id) in &group {
                    if *id == entry.id {
                        result[*index] = Some(entry.clone());
                    }
                }
            }
        }
        Ok(result)
    }

    fn reference_context(
        &self,
        reference: &SearchReference,
        reveal: bool,
    ) -> Result<Option<SearchContext>, super::NodeError> {
        let message_id = match reference {
            SearchReference::Account { message_id, .. }
            | SearchReference::Channel { message_id, .. }
            | SearchReference::LegacyDevice { message_id, .. } => {
                let Some(id) = *message_id else {
                    return Ok(None);
                };
                id
            }
        };
        if message_id == EventId::new([0; 32]) {
            return Ok(None);
        }
        if let SearchReference::Account { account_id, .. } = reference
            && account_id == &self.account_id()
        {
            return self.project_history(
                account_conversation_id(account_id, account_id),
                Some(account_id),
                if reveal {
                    super::queries::HistorySelection::Protected(message_id)
                } else {
                    super::queries::HistorySelection::Context(message_id)
                },
            );
        }
        let conversation = self
            .search_conversations()?
            .into_iter()
            .find(|conversation| conversation.matches(reference));
        let Some(conversation) = conversation else {
            return Ok(None);
        };
        let account = match &conversation.source {
            SearchSource::Account(account) => Some(account.as_str()),
            _ => None,
        };
        self.project_history(
            conversation.id,
            account,
            if reveal {
                super::queries::HistorySelection::Protected(message_id)
            } else {
                super::queries::HistorySelection::Context(message_id)
            },
        )
    }

    /// Shared people-facing device/account attribution. A current relay role
    /// masks an older human proof for the same device; offline verified human
    /// bindings remain eligible without treating the binding itself as history.
    pub(in crate::node) fn human_dm_peer_bindings(
        &self,
        peers: &[crate::discovery::roster::PeerRecord],
    ) -> Vec<(PublicIdentity, Option<String>, String)> {
        // Keep the current roster authoritative for each device. Signed proof
        // history lets legacy device-pair DMs remain searchable after expiry,
        // but must not revive an old human role for a live relay device.
        let mut seen_devices: std::collections::HashSet<String> =
            peers.iter().map(|peer| peer.public.user_id()).collect();
        let mut dm_peers: Vec<_> = peers
            .iter()
            .filter(|peer| !peer.post_office)
            .map(|peer| {
                (
                    peer.public.clone(),
                    peer.account_id.clone(),
                    peer.name.clone(),
                )
            })
            .collect();
        dm_peers.extend(self.historical_dm_peers().into_iter().filter_map(|proof| {
            seen_devices
                .insert(proof.user_id.clone())
                .then(|| (proof.public(), proof.account_id(), proof.name))
        }));
        dm_peers
    }

    // Candidate eligibility is shared; canonical projection and the legacy fast
    // scan retain their separate coverage/cost contracts.
    fn search_conversations(&self) -> Result<Vec<SearchConversation>, NodeError> {
        let mut conversations = Vec::new();
        let peers = self
            .roster
            .lock()
            .expect("roster mutex not poisoned")
            .peers();
        let live_devices: std::collections::HashSet<String> =
            peers.iter().map(|peer| peer.public.user_id()).collect();
        let dm_peers = self.human_dm_peer_bindings(&peers);
        for (public, account_id, name) in dm_peers {
            let conv = dm_conversation_id(&self.identity.public(), &public);
            conversations.push(SearchConversation {
                id: conv,
                target: public.user_id(),
                account_id,
                label: name,
                source: SearchSource::LegacyDevice(public),
            });
        }
        // Account-addressed DMs (the multi-device path the app uses) remain
        // searchable after every device leaves discovery. The durable message
        // index supplies account IDs; verified proofs provide names and prevent
        // relay-only accounts from becoming people-facing search results.
        let my_account = self.account.account_id();
        // None marks an account for which we only know relay devices. A human
        // device upgrades it to Some(name), even when the two share an account.
        let mut account_labels: std::collections::HashMap<String, Option<String>> =
            std::collections::HashMap::new();
        for peer in &peers {
            if let Some(acct) = &peer.account_id {
                let label = account_labels.entry(acct.clone()).or_default();
                if !peer.post_office && label.is_none() {
                    *label = Some(peer.name.clone());
                }
            }
        }
        for proof in self.historical_peer_proofs() {
            // A saved human proof must not override a newer live relay role for
            // the same device. Other offline human devices remain searchable.
            if live_devices.contains(&proof.user_id) {
                continue;
            }
            if let Some(acct) = proof.account_id() {
                let label = account_labels.entry(acct).or_default();
                if !proof.post_office && label.is_none() {
                    *label = Some(proof.name);
                }
            }
        }
        let mut accounts: std::collections::BTreeSet<String> =
            self.known_account_ids()?.into_iter().collect();
        accounts.extend(
            account_labels
                .iter()
                .filter_map(|(acct, label)| label.as_ref().map(|_| acct.clone())),
        );
        for acct in accounts {
            if matches!(account_labels.get(&acct), Some(None)) {
                continue;
            }
            let label = account_labels
                .get(&acct)
                .and_then(Clone::clone)
                .unwrap_or_else(|| acct.clone());
            let conv = account_conversation_id(&my_account, &acct);
            conversations.push(SearchConversation {
                id: conv,
                target: acct.clone(),
                account_id: Some(acct.clone()),
                label,
                source: SearchSource::Account(acct),
            });
        }
        for ch in self.list_channels()? {
            conversations.push(SearchConversation {
                id: ch.id,
                target: hex::encode(ch.id.as_bytes()),
                account_id: None,
                label: ch.name,
                source: SearchSource::Channel,
            });
        }
        Ok(conversations)
    }

    /// Scan one conversation's sent + received plaintext for a lowercased substring `q`,
    /// matching the same most-recent-`limit` window and the same `from_me`/`who`/`text`
    /// derivation as [`Node::history`] / [`Node::account_history`], while borrowing
    /// the stores rather than cloning their entry vectors. Recall
    /// tombstones keep their positions in the recent-message window while their
    /// plaintext is excluded from the returned matches.
    fn scan_conversation(
        &self,
        conv: ConversationId,
        q: &str,
        limit: usize,
        scope: SearchScope<'_>,
    ) -> Result<Vec<ScanMatch>, super::NodeError> {
        let account = match scope {
            SearchScope::Account(peer) => Some(peer),
            _ => None,
        };
        Ok(self
            .project_history(
                conv,
                account,
                super::queries::HistorySelection::Recent(limit, None),
            )?
            .into_iter()
            .flat_map(|context| context.messages)
            .filter(|row| {
                !row.recalled
                    && row.file.is_none()
                    && String::from_utf8_lossy(&row.text)
                        .to_lowercase()
                        .contains(q)
            })
            .map(|row| ScanMatch {
                from_me: row.from_me,
                who: row.who,
                text: row.text,
                wall_clock: row.wall_clock,
            })
            .collect())
    }
}

#[derive(Clone, Copy)]
enum SearchScope<'a> {
    LegacyDm,
    Account(&'a str),
    Channel,
}

/// One matching line from [`Node::scan_conversation`] (the fields `search` needs).
struct ScanMatch {
    from_me: bool,
    who: String,
    text: Vec<u8>,
    wall_clock: u64,
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;

struct SearchConversation {
    id: ConversationId,
    target: String,
    account_id: Option<String>,
    label: String,
    source: SearchSource,
}

enum SearchSource {
    Account(String),
    Channel,
    LegacyDevice(PublicIdentity),
}

impl SearchConversation {
    fn matches(&self, reference: &SearchReference) -> bool {
        match (reference, &self.source) {
            (SearchReference::Account { account_id, .. }, SearchSource::Account(account)) => {
                account_id == account
            }
            (SearchReference::Channel { channel_id, .. }, SearchSource::Channel) => {
                *channel_id == self.id
            }
            (
                SearchReference::LegacyDevice { device_id, .. },
                SearchSource::LegacyDevice(public),
            ) => *device_id == public.user_id(),
            _ => false,
        }
    }

    fn hit(&self, from_me: bool, who: String, text: Vec<u8>, wall_clock: u64) -> SearchHit {
        SearchHit {
            is_channel: matches!(self.source, SearchSource::Channel),
            target: self.target.clone(),
            account_id: self.account_id.clone(),
            label: self.label.clone(),
            from_me,
            who,
            text,
            wall_clock,
        }
    }
}
