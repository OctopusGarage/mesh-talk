//! Read-only conversation queries on [`Node`]: per-conversation history (channel, DM,
//! account), and the unified `history`. Full-text search lives in `search.rs`.
//! All are pure reads that serve plaintext from the sent/received stores — the wire
//! keys are single-use and gone, which IS the forward-secrecy property, not a gap.

use super::conversation::{account_conversation_id, dm_conversation_id};
use super::node::FileHistoryInfo;
use super::{DmEnvelope, HistoryEntry, MessageBody, MessageDestination, Node};
use crate::eventlog::event::{ConversationId, EventId};
use crate::identity::device::PublicIdentity;

pub(super) const CONTACT_HISTORY_BATCH: usize = 128;

#[cfg(test)]
thread_local! {
    static CONTACT_HISTORY_KEYS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn take_contact_history_keys() -> usize {
    CONTACT_HISTORY_KEYS.replace(0)
}

// Reuse the authenticated device bindings within one directory request only.
// Each batch still reads current call evidence and indexed transcript facts.
pub(super) struct ContactHistoryLookup<'a> {
    node: &'a Node,
    legacy: Option<LegacyContactBindings>,
    pub(super) phone: Option<&'a super::transcript_repository::PhoneHistoryPage<'a>>,
}

struct LegacyContactBindings {
    own_authors: Vec<[u8; 32]>,
    devices: std::collections::HashMap<String, Vec<[u8; 32]>>,
}

impl LegacyContactBindings {
    fn conversations<'a>(
        &'a self,
        account: &'a str,
    ) -> impl Iterator<Item = (&'a str, ConversationId)> + Clone + 'a {
        self.devices
            .get(account)
            .into_iter()
            .flatten()
            .flat_map(move |peer| {
                self.own_authors.iter().map(move |author| {
                    (
                        account,
                        super::conversation::dm_conversation_id_from_ed25519(author, peer),
                    )
                })
            })
    }
}

impl Node {
    /// Recheck exact account DM arrivals previously obtained through
    /// reception. Returns one retention flag per key, without message bodies.
    pub fn retained_account_arrivals(
        &self,
        arrivals: &[(String, EventId)],
    ) -> Result<Vec<bool>, super::NodeError> {
        if arrivals.len() > super::transcript_repository::MAX_PAGE_ROWS {
            return Err(crate::eventlog::LogError::InvalidPageBudget.into());
        }
        self.retained_message_arrivals(
            &arrivals
                .iter()
                .map(|(account, id)| (MessageDestination::Account(account.clone()), *id))
                .collect::<Vec<_>>(),
        )
    }

    /// Recheck one page of exact host receipts in their original namespaces.
    /// Membership and permission to display a group remain separate checks.
    pub fn retained_message_arrivals(
        &self,
        arrivals: &[(MessageDestination, EventId)],
    ) -> Result<Vec<bool>, super::NodeError> {
        use super::transcript_repository::{IncomingKey, MAX_PAGE_ROWS, TranscriptRepository};
        if arrivals.len() > MAX_PAGE_ROWS {
            return Err(crate::eventlog::LogError::InvalidPageBudget.into());
        }
        let own = self.account_id();
        let keys: Vec<_> = arrivals
            .iter()
            .map(|(target, id)| match target {
                MessageDestination::Account(peer) => (
                    account_conversation_id(&own, peer),
                    *id,
                    IncomingKey::AccountMessage,
                ),
                MessageDestination::Channel(group) => (*group, *id, IncomingKey::ChannelEvent),
            })
            .collect();
        let metadata = TranscriptRepository::incoming_metadata(&self.storage, &keys)?;
        let mut result = Vec::with_capacity(keys.len());
        for (((target, _), (conversation, id, _)), row) in arrivals.iter().zip(keys).zip(metadata) {
            let peer = match target {
                MessageDestination::Account(peer) => Some(peer.as_str()),
                MessageDestination::Channel(_) => None,
            };
            let visible = if let Some(row) = row {
                peer != Some(own.as_str())
                    && !self.temporary_hidden(conversation)?
                    && !row.deadline.is_some_and(|deadline| {
                        self.recipient_metadata_expired(deadline, id, row.clock)
                    })
                    && !self.message_recalled_selected(
                        conversation,
                        id,
                        peer,
                        peer.map(|_| row.sender.as_str()),
                    )?
            } else {
                false
            };
            result.push(visible);
        }
        Ok(result)
    }

    /// Latest retained message or file-card clock per canonical account chat,
    /// in input order. Zero denotes no visible activity. This is a list order
    /// hint only. Neither the clock nor the result is evidence of a read.
    pub fn account_activity_ms(&self, accounts: &[String]) -> Result<Vec<u64>, super::NodeError> {
        use super::transcript_repository::{MAX_PAGE_ROWS, TranscriptRepository};
        if accounts.len() > MAX_PAGE_ROWS {
            return Err(crate::eventlog::LogError::InvalidPageBudget.into());
        }
        let own = self.account_id();
        let conversations: Vec<_> = accounts
            .iter()
            .map(|id| account_conversation_id(&own, id))
            .collect();
        let mut clocks =
            TranscriptRepository::activity_ms(&self.storage, &conversations, self.expiry_now())?;
        for (id, clock) in conversations.into_iter().zip(&mut clocks) {
            if self.temporary_hidden(id)? {
                *clock = 0;
            }
        }
        Ok(clocks)
    }

    /// Encoded message and file-card bytes retained in this local profile's
    /// transcript stores, including channel history and stored conversation aliases.
    pub fn history_data_bytes(&self) -> Result<u64, super::NodeError> {
        Ok(super::transcript_repository::TranscriptRepository::history_data_bytes(&self.storage)?)
    }

    /// Accounts with committed sent, received or file-card history, including
    /// cleared/pruned account and verified legacy device-pair transcripts.
    /// Binding alone is not history. Each read selects at most 128 indexed keys;
    /// errors preserve uncertainty instead of becoming false absence.
    #[track_caller]
    pub fn accounts_with_ever_history(
        &self,
        accounts: &[String],
    ) -> Result<std::collections::HashSet<String>, super::NodeError> {
        self.contact_history_lookup().matching_accounts(accounts)
    }

    pub(super) fn contact_history_lookup(&self) -> ContactHistoryLookup<'_> {
        ContactHistoryLookup {
            node: self,
            legacy: None,
            phone: None,
        }
    }
}

impl ContactHistoryLookup<'_> {
    #[track_caller]
    pub(super) fn matching_accounts(
        &mut self,
        accounts: &[String],
    ) -> Result<std::collections::HashSet<String>, super::NodeError> {
        if accounts.is_empty() {
            return Ok(Default::default());
        }
        let node = self.node;
        let own = node.account.account_id();
        // Established call history is sufficient for this observation.
        // Release the documents guard before any transcript or roster read.
        let mut result: std::collections::HashSet<_> = {
            let documents = node.account_documents.lock().expect("documents mutex");
            accounts
                .iter()
                .filter(|account| documents.call_accounts.contains(*account))
                .cloned()
                .collect()
        };
        let canonical = node.indexed_history_accounts(
            self.phone,
            accounts
                .iter()
                .filter(|account| !result.contains(*account))
                .map(|account| (account.as_str(), account_conversation_id(&own, account))),
        )?;
        result.extend(canonical);
        let pending: std::collections::HashSet<_> = accounts
            .iter()
            .filter(|account| !result.contains(*account))
            .collect();
        if !pending.is_empty() {
            let bindings: &LegacyContactBindings = self
                .legacy
                .get_or_insert_with(|| node.legacy_contact_bindings());
            let pairs = pending
                .into_iter()
                .flat_map(|account| bindings.conversations(account));
            result.extend(node.indexed_history_accounts(self.phone, pairs)?);
        }
        Ok(result)
    }
}

impl Node {
    /// Contact-specific optional classification: protect supplied canonical
    /// accounts and return positive offline legacy account candidates as well.
    /// This remains separate from generic known-account enumeration so hosts
    /// can retain baseline rows if this extra classification is unavailable.
    #[track_caller]
    pub fn contact_history_account_ids(
        &self,
        accounts: &[String],
    ) -> Result<std::collections::HashSet<String>, super::NodeError> {
        let empty = std::collections::HashSet::new();
        self.additional_contact_history_account_ids(
            accounts.iter().map(String::as_str),
            &empty,
            &empty,
        )
    }

    /// Return only additional history contacts for this roster observation.
    /// The caller already has durable evidence for `known_history` and omits
    /// `deleted` from its presentation. Neither set supplies evidence here.
    /// Unlisted offline peers still need their verified legacy bindings checked.
    #[track_caller]
    pub fn additional_contact_history_account_ids<'a>(
        &self,
        accounts: impl IntoIterator<Item = &'a str>,
        known_history: &std::collections::HashSet<String>,
        deleted: &std::collections::HashSet<String>,
    ) -> Result<std::collections::HashSet<String>, super::NodeError> {
        let needed = |account: &str| !known_history.contains(account) && !deleted.contains(account);
        // Call history already establishes eligibility, including for offline
        // peers. Release the document guard before touching storage or roster.
        let mut result: std::collections::HashSet<_> = self
            .account_documents
            .lock()
            .expect("documents mutex")
            .call_accounts
            .iter()
            .filter(|account| needed(account))
            .cloned()
            .collect();
        let own = self.account.account_id();
        // The public input can be a single-pass iterator. Keep only borrowed
        // names for one replayable page, deriving keys lazily in batches.
        const ACCOUNT_PAGE: usize = 8192;
        let accounts = accounts.into_iter();
        let wide = accounts.size_hint().0 > 2 * CONTACT_HISTORY_BATCH;
        let mut pending = accounts.filter(|account| needed(account) && !result.contains(*account));
        let canonical_key = |account: &'a str| (account, account_conversation_id(&own, account));
        let canonical = if wide {
            let mut found = std::collections::HashSet::new();
            loop {
                let page: Vec<_> = pending.by_ref().take(ACCOUNT_PAGE).collect();
                found.extend(self.roster_history_accounts(
                    page.len(),
                    page.iter().copied().map(canonical_key),
                )?);
                if page.len() < ACCOUNT_PAGE {
                    break;
                }
            }
            found
        } else {
            self.indexed_history_accounts(None, pending.map(canonical_key))?
        };
        result.extend(canonical);
        // Filter each verified peer before expanding the local signing keys.
        let bindings = self.legacy_contact_bindings();
        let eligible = bindings
            .devices
            .iter()
            .filter(|(account, _)| needed(account) && !result.contains(*account));
        let devices = eligible
            .clone()
            .map(|(_, peers)| peers.len())
            .sum::<usize>();
        let count = devices.saturating_mul(bindings.own_authors.len());
        let pairs = eligible.flat_map(|(account, _)| bindings.conversations(account));
        let legacy = self.roster_history_accounts(count, pairs)?;
        result.extend(legacy);
        Ok(result)
    }

    #[track_caller]
    fn roster_history_accounts<'a>(
        &self,
        count: usize,
        pairs: impl Iterator<Item = (&'a str, ConversationId)> + Clone,
    ) -> Result<std::collections::HashSet<String>, super::NodeError> {
        // Only sample for wide reads. A restored identity can multiply
        // a handful of peer devices into thousands of conversation keys.
        if count > 2 * CONTACT_HISTORY_BATCH
            && let Some(index) =
                super::transcript_repository::HistoryPrefixes::for_roster(&self.storage)?
        {
            let possible = if index.is_empty() {
                // No transcript rows: skip deriving the IDs too.
                Default::default()
            } else {
                self.indexed_history_accounts(
                    None,
                    pairs.clone().filter(|(_, key)| index.may_contain(key)),
                )?
            };
            if index.still_current(&self.storage)? {
                return Ok(possible);
            }
            // Discard the provisional selection and replay once after a write.
        }
        self.indexed_history_accounts(None, pairs)
    }

    fn legacy_contact_bindings(&self) -> LegacyContactBindings {
        let peers = self
            .roster
            .lock()
            .expect("roster mutex not poisoned")
            .peers();
        let own = self.account.account_id();
        // The existing owners authenticate each source: current identity,
        // recovery-origin journal (64), and own certified-device registry (64).
        // Deduplicate at most 129 signing keys; never synthesize exchange keys.
        let own_authors = std::iter::once(self.identity.public().ed25519_pub)
            .chain(
                self.recovery_origins
                    .iter()
                    .map(|origin| *origin.ed25519_pub()),
            )
            .chain(
                self.linked_devices()
                    .into_iter()
                    .map(|device| device.public.ed25519_pub),
            )
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut devices = std::collections::HashMap::<_, Vec<_>>::new();
        for (public, account, _) in self.human_dm_peer_bindings(&peers) {
            if let Some(account) = account.filter(|account| account != &own) {
                devices.entry(account).or_default().push(public.ed25519_pub);
            }
        }
        LegacyContactBindings {
            own_authors,
            devices,
        }
    }

    #[track_caller]
    fn indexed_history_accounts<'a>(
        &self,
        phone: Option<&super::transcript_repository::PhoneHistoryPage<'_>>,
        associations: impl IntoIterator<Item = (&'a str, ConversationId)>,
    ) -> Result<std::collections::HashSet<String>, super::NodeError> {
        let mut associations = associations.into_iter();
        let mut result = std::collections::HashSet::new();
        loop {
            let batch: Vec<_> = associations.by_ref().take(CONTACT_HISTORY_BATCH).collect();
            if batch.is_empty() {
                return Ok(result);
            }
            #[cfg(test)]
            CONTACT_HISTORY_KEYS.set(CONTACT_HISTORY_KEYS.get() + batch.len());
            let conversations: Vec<_> = batch
                .iter()
                .map(|(_, conversation)| *conversation)
                .collect();
            let known = match phone {
                Some(history) => history.read(&conversations)?,
                None => super::transcript_repository::ever_history_conversations(
                    &self.storage,
                    &conversations,
                )?,
            };
            result.extend(
                batch
                    .into_iter()
                    .filter_map(|(account, conversation)| {
                        known.contains(&conversation).then_some(account)
                    })
                    .map(str::to_owned),
            );
        }
    }

    /// Capture while holding the event-log guard, before loading selected plaintext.
    /// A Ready checkpoint is not a lease: the captured source is checked again
    /// after recall materialization, immediately before publishing the result.
    pub(in crate::node) fn capture_history_read_source(
        &self,
        conversation: ConversationId,
    ) -> Result<Option<super::channel::checkpoint::ChannelSource>, crate::eventlog::LogError> {
        if !self.channel_checkpoints.history_read_ready(conversation)? {
            return Err(crate::eventlog::LogError::StaleCursor);
        }
        self.channel_checkpoints.source_binding(conversation)
    }
    pub(in crate::node) fn check_history_read_source(
        &self,
        conversation: ConversationId,
        source: Option<&super::channel::checkpoint::ChannelSource>,
    ) -> Result<(), crate::eventlog::LogError> {
        if !self.channel_checkpoints.history_read_ready(conversation)? {
            return Err(crate::eventlog::LogError::StaleCursor);
        }
        if let Some(source) = source {
            self.channel_checkpoints.check_source(source)
        } else if self
            .channel_checkpoints
            .source_binding(conversation)?
            .is_some()
        {
            Err(crate::eventlog::LogError::StaleCursor)
        } else {
            Ok(())
        }
    }

    /// Invalidation hint for a channel window and its reaction counts.
    /// A control can change a count while all visible message IDs stay put.
    /// Read before projecting the window. Never use as membership evidence.
    pub fn channel_history_revision(
        &self,
        channel: ConversationId,
    ) -> Result<u64, crate::eventlog::LogError> {
        let log = self.log.lock().expect("log mutex");
        Ok(log
            .repository()?
            .metadata(&channel)?
            .map_or(0, |row| row.revision as u64))
    }

    /// The last `limit` messages of a channel in deterministic causal order.
    /// Sender-key wire keys are single-use and gone after one decrypt, so history is
    /// served from the stores — our own sent plaintext from the sent sidecar, plus the
    /// plaintext of others' messages we decrypted on receipt (the received store). That
    /// IS the forward-secrecy property, not a limitation. Returns empty for an unknown
    /// channel.
    pub fn channel_history(
        &self,
        channel: ConversationId,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, super::NodeError> {
        self.channel_history_since(channel, limit, None)
    }

    pub fn channel_history_since(
        &self,
        channel: ConversationId,
        limit: usize,
        since_ms: Option<u64>,
    ) -> Result<Vec<HistoryEntry>, super::NodeError> {
        self.channel_projection(channel, HistorySelection::Recent(limit, since_ms))
            .map(|context| context.map_or_else(Vec::new, |context| context.messages))
    }

    /// Navigate by logical ID, including a recalled or protected anchor.
    /// The ordinary history projection still redacts unavailable content.
    pub fn channel_history_window(
        &self,
        channel: ConversationId,
        anchor: EventId,
    ) -> Result<Option<super::SearchContext>, super::NodeError> {
        self.channel_projection(channel, HistorySelection::Window(anchor))
    }

    fn channel_projection(
        &self,
        channel: ConversationId,
        selection: HistorySelection<'_>,
    ) -> Result<Option<super::SearchContext>, super::NodeError> {
        // Signed channel identity is authoritative even before a restored
        // channel appears in presentation. The selected history path below
        // independently checks canonical/recall readiness before hydration.
        if !self
            .log
            .lock()
            .expect("log mutex")
            .repository()?
            .has_kind(&channel, crate::eventlog::EventKind::MembershipChange)?
            && self.channel_shared_reference(channel).is_none()
        {
            return Ok(None);
        }
        self.project_history(channel, None, selection)
    }

    /// The last `limit` messages of the DM with `peer`, both directions, in time
    /// order. Convenience wrapper that derives the conversation id.
    pub fn dm_history(
        &self,
        peer: &PublicIdentity,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, super::NodeError> {
        let conv = dm_conversation_id(&self.identity.public(), peer);
        self.history(conv, limit)
    }

    /// Account-level conversation history with `peer_account_id`, merging our sent
    /// copies (recorded once under the account conversation) and the per-device copies
    /// we received and filed under it. `from_me` is derived from the recorded sender
    /// account, so self-synced copies of our own sends show as ours.
    pub fn account_history(
        &self,
        peer_account_id: &str,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, super::NodeError> {
        self.account_history_since(peer_account_id, limit, None)
    }

    /// Resolve a page by a logical message ID in this exact conversation.
    /// A recall still occupies its original position. As with search context,
    /// never export the original text of a recalled row.
    pub fn account_history_window(
        &self,
        peer_account_id: &str,
        anchor: EventId,
    ) -> Result<Option<super::SearchContext>, super::NodeError> {
        self.project_history(
            account_conversation_id(&self.account.account_id(), peer_account_id),
            Some(peer_account_id),
            HistorySelection::Window(anchor),
        )
    }

    pub fn account_history_since(
        &self,
        peer_account_id: &str,
        limit: usize,
        since_ms: Option<u64>,
    ) -> Result<Vec<HistoryEntry>, super::NodeError> {
        self.project_history(
            account_conversation_id(&self.account.account_id(), peer_account_id),
            Some(peer_account_id),
            HistorySelection::Recent(limit, since_ms),
        )
        .map(|context| context.map_or_else(Vec::new, |context| context.messages))
    }

    /// The last `limit` messages of `conversation`, both directions, sorted by
    /// wall-clock: our own sent plaintext from the local sidecar, plus the plaintext
    /// of peer-authored messages we decrypted on receipt (from the received store).
    /// The wire ratchet key is single-use and gone, so history is served from the
    /// stores — that IS the forward-secrecy property, not a limitation.
    pub fn history(
        &self,
        conversation: ConversationId,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, super::NodeError> {
        self.project_history(conversation, None, HistorySelection::Recent(limit, None))
            .map(|context| context.map_or_else(Vec::new, |context| context.messages))
    }

    /// The host installs the account's policy before exposing history and on preference commits.
    pub fn set_local_history_policy(&self, window_ms: u64, hidden_through_ms: u64) {
        *self.local_history_policy.write().expect("history policy") =
            (window_ms, hidden_through_ms);
    }

    pub(in crate::node) fn history_hidden_through(&self) -> Option<u64> {
        let (window, floor) = *self.local_history_policy.read().expect("history policy");
        let rolling = (window != 0)
            .then(|| self.expiry_now().checked_sub(window))
            .flatten();
        rolling.max((floor != 0).then_some(floor))
    }

    /// Canonical metadata ranks persist across ordinary reads. SQL selects the
    /// requested ranks and admits their byte cost before any transcript body load.
    pub(in crate::node) fn project_history(
        &self,
        conversation: ConversationId,
        account: Option<&str>,
        selection: HistorySelection<'_>,
    ) -> Result<Option<super::search::SearchContext>, super::NodeError> {
        use super::delivery_store::DeliveryTransaction;
        use super::transcript_repository::{FILES, RECEIVED, SENT, TranscriptPageLimit};
        use crate::eventlog::repository::order::{
            CausalOrder, OrderReadiness, OrderWorkBudget,
            combined::{HistoryAppendPrefix, HistoryInputStamp, HistorySelector},
        };
        use std::collections::{HashMap, HashSet};
        let selected_ids: Vec<EventId>;
        if self.temporary_hidden(conversation)? {
            return Ok(None);
        }
        let selection = match selection {
            HistorySelection::Selected(ids) => {
                if ids
                    .len()
                    .checked_mul(std::mem::size_of::<EventId>())
                    .is_none_or(|bytes| bytes > 8 * 1024 * 1024)
                {
                    return Err(crate::eventlog::LogError::InvalidPageBudget.into());
                }
                selected_ids = self.file_message_logical_ids(conversation, ids)?;
                HistorySelection::Selected(&selected_ids)
            }
            HistorySelection::Context(id) => {
                HistorySelection::Context(self.file_message_logical_id(conversation, id)?)
            }
            HistorySelection::Protected(id) => {
                HistorySelection::Protected(self.file_message_logical_id(conversation, id)?)
            }
            other => other,
        };
        let mut is_channel = account.is_none()
            && (self.channel_shared_reference(conversation).is_some()
                || self
                    .archived_channels
                    .iter()
                    .any(|ch| ch.id == conversation)
                || self
                    .channels
                    .lock()
                    .expect("channels mutex")
                    .state(&conversation)
                    .is_some());
        let now = self.expiry_now();
        let me = self.user_id();
        let my_account = self.account_id();
        let own_devices: HashSet<_> = self
            .linked_devices()
            .into_iter()
            .map(|d| d.public.user_id())
            .collect();
        let recovered_me: HashSet<_> = self.recovery_origins.iter().map(|a| a.user_id()).collect();
        let file_book = self.files.lock().expect("file book mutex").clone();
        let delivery = self.delivery.lock().expect("delivery mutex");
        let log = self.log.lock().expect("log mutex");
        let repository = log.repository()?;
        is_channel |= account.is_none()
            && repository.has_kind(&conversation, crate::eventlog::EventKind::MembershipChange)?;
        let read_source = self.capture_history_read_source(conversation)?;
        if let HistorySelection::Recent(_, Some(since)) = selection
            && !delivery
                .pending_transactions()
                .iter()
                .any(|tx| match tx.body() {
                    DeliveryTransaction::Outgoing { sent, .. }
                    | DeliveryTransaction::ChannelOutgoing { sent, .. } => {
                        sent.conversation == conversation && sent.wall_clock >= since
                    }
                    DeliveryTransaction::OutgoingManifest { received, .. } => {
                        received.conversation == conversation && received.wall_clock >= since
                    }
                    _ => false,
                })
            && !super::transcript_repository::TranscriptRepository::has_history_since(
                &self.storage,
                conversation,
                since,
            )?
        {
            return Ok(None);
        }
        let sent = self.sentlog.lock().expect("sent mutex");
        let recovered = self.recovered_sent_ids.lock().expect("recovered ids mutex");
        let received = self.received.lock().expect("received mutex");
        let files = self.received_files.lock().expect("file transcript mutex");
        let identities = self
            .file_message_identities
            .lock()
            .expect("file identity mutex");
        let suppression = self.account_suppression.lock().expect("suppression mutex");
        let pending = delivery.pending_transactions();
        let pending_ids: HashMap<_, _> = pending
            .iter()
            .filter_map(|tx| match tx.body() {
                DeliveryTransaction::Outgoing { message, sent, .. }
                    if sent.conversation == conversation =>
                {
                    Some((sent.seq, message.logical_id))
                }
                _ => None,
            })
            .collect();
        let author = crate::eventlog::Author::from_ed25519(self.identity.public().ed25519_pub);
        let mut token = Vec::new();
        token.extend(my_account.as_bytes());
        token.extend(self.identity.public().ed25519_pub);
        token.push(u8::from(account.is_some()));
        token.push(u8::from(is_channel));
        token.extend(b"file-history-eligibility-v3");
        let file_eligible = |ordinal| {
            if account.is_none() {
                file_book.historical_eligible_ordinal(ordinal)
            } else {
                file_book.eligible_ordinal(ordinal)
            }
        };
        let file_revision = if account.is_none() {
            file_book.historical_revision()?
        } else {
            file_book.revision()?
        };
        let (file_offers, file_deletions) = file_book.historical_revisions()?;
        let file_identities = identities.revision()?;
        let mut stable = token.clone();
        for revision in [
            sent.rewrite_revision(),
            received.rewrite_revision(),
            files.rewrite_revision(),
            file_deletions,
            recovered
                .as_ref()
                .map(|r| r.revision())
                .transpose()?
                .unwrap_or(0),
            suppression.len()? as u64,
            repository.destructive_policy_revision()? as u64,
        ] {
            stable.extend(revision.to_be_bytes());
        }
        for revision in [
            sent.conversation_revision(&conversation)?,
            received.conversation_revision(&conversation)?,
            files.conversation_revision(&conversation)?,
            file_revision,
            recovered
                .as_ref()
                .map(|r| r.revision())
                .transpose()?
                .unwrap_or(0),
            file_identities,
            suppression.len()? as u64,
            repository
                .metadata(&conversation)?
                .map_or(0, |m| m.revision as u64),
        ] {
            token.extend(revision.to_be_bytes());
        }
        for tx in pending {
            token.extend(tx.id().as_bytes());
            stable.extend(tx.id().as_bytes());
        }
        repository.initialize_history_order()?;
        let signed = if is_channel {
            while repository.ensure_order(&conversation, CausalOrder::WallClock)?
                != OrderReadiness::Ready
            {
                repository.order_step(
                    &conversation,
                    CausalOrder::WallClock,
                    OrderWorkBudget::default(),
                )?;
            }
            repository.order_generation(&conversation, CausalOrder::WallClock)?
        } else {
            None
        };
        let stamp = HistoryInputStamp {
            visibility: &stable,
            file_offers,
            file_identities,
        };
        let append = repository.history_append_generation(
            &conversation,
            &token,
            stamp,
            now,
            signed,
            (account.is_none() && !is_channel).then_some(author),
        )?;
        let append = match append {
            Some((generation, prefix))
                if !generation.ready
                    && file_prefix_changed(
                        conversation,
                        prefix,
                        stamp,
                        &files,
                        &identities,
                        &file_book,
                    )? =>
            {
                None
            }
            other => other,
        };
        let (mut generation, mut prefix): (_, Option<HistoryAppendPrefix>) = match append {
            Some((generation, prefix)) => (generation, Some(prefix)),
            None => (
                repository.history_generation(&conversation, &token, now, signed)?,
                None,
            ),
        };
        loop {
            if generation.ready {
                break;
            }
            let mut scanned = prefix.map_or([0; 3], |p| p.after);
            let mut rebuild = false;
            for kind in [SENT, RECEIVED, FILES] {
                let input = (kind - SENT) as usize;
                let mut after = (scanned[input] > 0).then_some(scanned[input]);
                loop {
                    let page = match kind {
                        SENT => sent.header_scan_page(
                            Some(&conversation),
                            after,
                            TranscriptPageLimit::default(),
                        )?,
                        RECEIVED => received.header_scan_page(
                            Some(&conversation),
                            after,
                            TranscriptPageLimit::default(),
                        )?,
                        _ => files.header_scan_page(
                            Some(&conversation),
                            after,
                            TranscriptPageLimit::default(),
                        )?,
                    };
                    if page.rows.is_empty() {
                        break;
                    }
                    let mut candidates = Vec::new();
                    for header in page.rows {
                        after = Some(header.ordinal);
                        if kind == FILES && !file_eligible(header.ordinal)? {
                            continue;
                        }
                        if header.deadline.is_some_and(|d| d <= now) {
                            continue;
                        }
                        let original = if kind == SENT {
                            None
                        } else {
                            Some(EventId::new(header.key.as_slice().try_into().map_err(
                                |_| {
                                    crate::eventlog::LogError::CorruptFile(
                                        "invalid history event key".into(),
                                    )
                                },
                            )?))
                        };
                        let id = if kind == SENT {
                            if account.is_some() {
                                header.logical_id.unwrap_or(EventId::new([0; 32]))
                            } else {
                                recovered
                                    .as_ref()
                                    .map(|r| r.id_for_header(&header))
                                    .transpose()?
                                    .flatten()
                                    .or(pending_ids.get(&header.sequence).copied())
                                    .or(repository
                                        .authored_header(&conversation, author, header.sequence)?
                                        .map(|h| h.id))
                                    .unwrap_or(EventId::new([0; 32]))
                            }
                        } else if kind == RECEIVED {
                            if account.is_some() {
                                header.logical_id.unwrap_or(EventId::new([0; 32]))
                            } else {
                                original.unwrap()
                            }
                        } else {
                            if header.file_conversation.is_none()
                                || delivery.file_erased(conversation, original.unwrap())
                            {
                                continue;
                            }
                            identities
                                .logical_for_ordinal(header.ordinal)?
                                .ok_or_else(|| {
                                    crate::eventlog::LogError::CorruptFile(
                                        "file selector disappeared".into(),
                                    )
                                })?
                        };
                        if suppression.contains(conversation, id)? {
                            continue;
                        }
                        let bytes = header
                            .body_bytes
                            .checked_add(header.sender_bytes)
                            .and_then(|n| n.checked_mul(3))
                            .and_then(|n| {
                                n.checked_add(if kind == FILES { 32 * 1024 } else { 512 })
                            })
                            .ok_or(crate::eventlog::LogError::RepositoryCounterExhausted)?;
                        let candidate = HistorySelector {
                            id,
                            clock: header.wall_clock,
                            source_kind: kind,
                            ordinal: header.ordinal,
                            priority: kind * 2,
                            sequence: header.sequence,
                            charged_bytes: bytes,
                        };
                        candidates.push((candidate, header.deadline));
                    }
                    if !repository.history_add_page(
                        &conversation,
                        generation.job,
                        prefix,
                        &candidates,
                    )? {
                        rebuild = true;
                        break;
                    }
                }
                if rebuild {
                    break;
                }
                scanned[input] = after.unwrap_or(0);
            }
            if rebuild {
                generation = repository.history_generation(&conversation, &token, now, signed)?;
                prefix = None;
                continue;
            }
            // The delivery journal is already bounded to 32 transactions/8 MiB.
            // Pending accepted rows remain visible until their ordinary projection commits.
            for (index, tx) in pending.iter().enumerate() {
                let row = match tx.body() {
                    DeliveryTransaction::Outgoing { message, sent, .. }
                        if sent.conversation == conversation =>
                    {
                        Some((
                            message.logical_id,
                            sent.wall_clock,
                            4,
                            3,
                            sent.seq,
                            sent.plaintext.as_slice(),
                        ))
                    }
                    DeliveryTransaction::OutgoingManifest { received, .. }
                        if received.conversation == conversation =>
                    {
                        Some((
                            identities.row_logical(received)?,
                            received.wall_clock,
                            5,
                            7,
                            0,
                            received.plaintext.as_slice(),
                        ))
                    }
                    DeliveryTransaction::ChannelOutgoing { events, sent, .. }
                        if sent.conversation == conversation
                            && events.last().is_some_and(|e| {
                                e.kind == crate::eventlog::EventKind::FileManifest
                            }) =>
                    {
                        Some((
                            events.last().unwrap().id,
                            sent.wall_clock,
                            6,
                            8,
                            sent.seq,
                            sent.plaintext.as_slice(),
                        ))
                    }
                    _ => None,
                };
                let Some((id, clock, kind, priority, sequence, plain)) = row else {
                    continue;
                };
                let deadline = super::expiry_policy::plaintext_deadline(plain);
                if deadline.is_some_and(|d| d <= now)
                    || suppression.contains(conversation, id)?
                    || (kind != 4 && delivery.file_erased(conversation, id))
                {
                    continue;
                }
                repository.history_add(
                    &conversation,
                    generation.job,
                    HistorySelector {
                        id,
                        clock,
                        source_kind: kind,
                        ordinal: index as i64,
                        priority,
                        sequence,
                        charged_bytes: plain.len() * 3 + if kind == 4 { 512 } else { 32 * 1024 },
                    },
                    deadline,
                )?;
            }
            while !generation.ready {
                generation = repository.history_order_step(generation.job)?;
            }
            repository.history_finish_inputs(
                &conversation,
                generation.job,
                stamp,
                scanned,
                sent.maximum_sequence(&conversation)?,
            )?;
            break;
        }
        let (start, end, newer) = match selection {
            HistorySelection::Recent(limit, _) => {
                (generation.count.saturating_sub(limit), generation.count, 0)
            }
            HistorySelection::Selected(_) => (0, 0, 0),
            HistorySelection::Context(id)
            | HistorySelection::Window(id)
            | HistorySelection::Protected(id) => {
                let Some(rank) = repository.history_rank(generation.job, id)? else {
                    return Ok(None);
                };
                if matches!(selection, HistorySelection::Protected(_)) {
                    (rank, rank + 1, generation.count - rank - 1)
                } else {
                    (
                        rank.saturating_sub(super::SearchContext::SIDE_LIMIT),
                        (rank + super::SearchContext::SIDE_LIMIT + 1).min(generation.count),
                        generation.count - rank - 1,
                    )
                }
            }
        };
        let since_local = self
            .history_hidden_through()
            .map(|clock| clock.saturating_add(1));
        let mut selectors = Vec::new();
        let mut budget = 8 * 1024 * 1024usize;
        if let HistorySelection::Selected(ids) = selection {
            for id in ids {
                if let Some(rank) = repository.history_rank(generation.job, *id)? {
                    let page = match since_local {
                        Some(since) => repository.history_selectors_since(
                            generation.job,
                            rank,
                            rank + 1,
                            budget,
                            Some(since),
                        )?,
                        None => {
                            repository.history_selectors(generation.job, rank, rank + 1, budget)?
                        }
                    };
                    for row in page {
                        budget -= row.charged_bytes;
                        selectors.push((rank, row));
                    }
                }
            }
            selectors.sort_by_key(|(rank, _)| *rank);
            selectors.dedup_by_key(|(_, row)| row.id);
        } else {
            let mut cursor = start;
            while cursor < end {
                let page_end = (cursor + 128).min(end);
                let since = match selection {
                    HistorySelection::Recent(_, since) => since,
                    _ => None,
                };
                let page = repository.history_selectors_since(
                    generation.job,
                    cursor,
                    page_end,
                    budget,
                    since.max(since_local),
                )?;
                for row in page {
                    budget -= row.charged_bytes;
                    selectors.push((cursor, row));
                }
                cursor = page_end;
            }
        }
        let mut messages = Vec::new();
        let mut authors = Vec::new();
        for (_, selector) in selectors {
            let mut author_account = None;
            let mut ingress_id = selector.id;
            let (plain, from, file) = match selector.source_kind {
                SENT => {
                    let row = sent.row_by_ordinal(selector.ordinal)?.ok_or_else(|| {
                        crate::eventlog::LogError::CorruptFile("sent selector disappeared".into())
                    })?;
                    (row.plaintext, None, false)
                }
                RECEIVED | FILES => {
                    if selector.source_kind == FILES && !file_eligible(selector.ordinal)? {
                        continue;
                    }
                    let row = if selector.source_kind == RECEIVED {
                        received.row_by_ordinal(selector.ordinal)?
                    } else {
                        files.row_by_ordinal(selector.ordinal)?
                    }
                    .ok_or_else(|| {
                        crate::eventlog::LogError::CorruptFile(
                            "received selector disappeared".into(),
                        )
                    })?;
                    if selector.source_kind == FILES {
                        ingress_id = row.event_id;
                        author_account = identities.row_author_account(&row)?;
                    }
                    (row.plaintext, Some(row.from), selector.source_kind == FILES)
                }
                _ => match pending
                    .get(usize::try_from(selector.ordinal).map_err(|_| {
                        crate::eventlog::LogError::CorruptFile("invalid pending ordinal".into())
                    })?)
                    .ok_or_else(|| {
                        crate::eventlog::LogError::CorruptFile(
                            "pending history selector disappeared".into(),
                        )
                    })?
                    .body()
                {
                    DeliveryTransaction::Outgoing { sent, .. } => {
                        (sent.plaintext.clone(), None, false)
                    }
                    DeliveryTransaction::OutgoingManifest { received, .. } => (
                        received.plaintext.clone(),
                        Some(received.from.clone()),
                        true,
                    ),
                    DeliveryTransaction::ChannelOutgoing { sent, .. } => {
                        (sent.plaintext.clone(), None, true)
                    }
                    _ => {
                        return Err(crate::eventlog::LogError::CorruptFile(
                            "invalid pending history selector".into(),
                        )
                        .into());
                    }
                },
            };
            let from_me = from.as_ref().is_none_or(|from| {
                if file {
                    from == &me || own_devices.contains(from) || recovered_me.contains(from)
                } else if account.is_some() {
                    from == &my_account
                } else {
                    own_devices.contains(from)
                }
            });
            let envelope = account.and_then(|_| DmEnvelope::decode_ref(&plain));
            let inner = if file {
                plain.as_slice()
            } else {
                envelope.as_ref().map_or(plain.as_slice(), |e| e.body)
            };
            if from.is_some() && self.recipient_expired(inner, selector.id, selector.clock) {
                continue;
            }
            let row = HistoryRow {
                id: selector.id,
                wall_clock: selector.clock,
                from_me,
                who: if from_me {
                    "you"
                } else {
                    from.as_deref().unwrap_or("you")
                },
                plaintext: inner,
                expires_at_ms: super::expiry_policy::plaintext_deadline(&plain),
                file,
            };
            let mut entry = row.decode();
            if file {
                entry.file_message_aliases = identities.aliases(conversation, selector.id)?;
            }
            if !from_me {
                entry.received_via = if file {
                    self.reception_effects.received_file_via(
                        conversation,
                        ingress_id,
                        &entry.file_message_aliases,
                    )?
                } else {
                    self.reception_effects
                        .received_via(conversation, ingress_id)?
                };
            }
            entry.reply_to = entry
                .reply_to
                .map(|target| identities.logical(conversation, target))
                .transpose()?;
            if matches!(selection,HistorySelection::Protected(id) if id==selector.id)
                && entry.protection.is_some()
                && !file
            {
                entry.text = MessageBody::decode_revealed(inner).text;
            }
            authors.push(if from_me {
                Some(my_account.clone())
            } else if file {
                author_account
            } else if account.is_some() {
                from.clone()
            } else {
                None
            });
            messages.push(entry);
        }
        drop(suppression);
        drop(identities);
        drop(files);
        drop(received);
        drop(recovered);
        drop(sent);
        drop(log);
        drop(delivery);
        self.mark_recall_policy(conversation, account.is_some(), &mut messages)?;
        let mut recalled = HashSet::new();
        for (entry, author) in messages.iter().zip(&authors) {
            if self.message_recalled_selected(conversation, entry.id, account, author.as_deref())? {
                recalled.insert(entry.id);
            }
        }
        if matches!(selection,HistorySelection::Context(id)|HistorySelection::Protected(id) if recalled.contains(&id))
        {
            return Ok(None);
        }
        tombstone_recalled(&mut messages, &recalled);
        if matches!(
            selection,
            HistorySelection::Context(_)
                | HistorySelection::Window(_)
                | HistorySelection::Protected(_)
        ) {
            for entry in &mut messages {
                entry.recalled_text = None;
            }
        }
        self.check_history_read_source(conversation, read_source.as_ref())?;
        // Recheck after potentially slow projection and recall reads.
        if self.temporary_hidden(conversation)? {
            return Ok(None);
        }
        let cutoff = self.history_hidden_through();
        let now = self.expiry_now();
        messages.retain(|entry| {
            cutoff.is_none_or(|floor| entry.wall_clock > floor)
                && entry.expires_at_ms.is_none_or(|deadline| deadline > now)
        });
        if matches!(selection, HistorySelection::Context(id) | HistorySelection::Window(id) | HistorySelection::Protected(id)
            if !messages.iter().any(|entry| entry.id == id))
        {
            return Ok(None);
        }
        Ok(Some(super::search::SearchContext {
            messages,
            newer_entries: newer,
        }))
    }
}

#[derive(Clone, Copy)]
pub(in crate::node) enum HistorySelection<'a> {
    Selected(&'a [EventId]),
    Recent(usize, Option<u64>),
    Context(EventId),
    Window(EventId),
    Protected(EventId),
}

struct HistoryRow<'a> {
    id: EventId,
    wall_clock: u64,
    from_me: bool,
    who: &'a str,
    plaintext: &'a [u8],
    expires_at_ms: Option<u64>,
    file: bool,
}

impl HistoryRow<'_> {
    fn decode(&self) -> HistoryEntry {
        #[cfg(test)]
        PROJECTION_DECODES.with(|count| count.set(count.get() + 1));
        let body = if self.file {
            MessageBody::new(Vec::new(), None)
        } else {
            MessageBody::decode(self.plaintext)
        };
        let file = if self.file {
            let manifest =
                crate::file::decode_manifest(self.plaintext).expect("validated file history");
            Some(FileHistoryInfo {
                transfer_mode: manifest.transfer_mode(),
                image_dimensions: manifest.image_dimensions(),
                file_conv: manifest.file_conv(),
                name: if manifest.protection().is_some() {
                    "Protected image".into()
                } else {
                    manifest.name().to_string()
                },
                size: manifest.original_size(),
                mime: manifest.mime().to_string(),
                media: crate::node::media_store::manifest_is_media(&manifest),
            })
        } else {
            None
        };
        HistoryEntry {
            received_via: None,
            id: self.id,
            file_message_aliases: Vec::new(),
            wall_clock: self.wall_clock,
            from_me: self.from_me,
            who: self.who.to_string(),
            text: body.text,
            protection: if self.file {
                crate::file::decode_manifest(self.plaintext).and_then(|m| m.protection())
            } else {
                body.protection
            },
            reply_to: body.reply_to,
            expires_at_ms: self.expires_at_ms,
            file,
            unlimited_recall: false,
            recalled: false,
            recalled_text: None,
            sticker: body.sticker,
            forwarded: body.forwarded,
        }
    }
}

#[cfg(test)]
thread_local! { static PROJECTION_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
pub(super) fn reset_projection_decodes() {
    PROJECTION_DECODES.with(|count| count.set(0));
}
#[cfg(test)]
pub(super) fn projection_decodes() -> usize {
    PROJECTION_DECODES.with(std::cell::Cell::get)
}

/// Blank the content of any entry whose id was recalled, keeping its slot (sender +
/// position) so the UI can render an "X recalled a message" placeholder. The plaintext /
/// file metadata of a recalled message is never returned.
fn tombstone_recalled(entries: &mut [HistoryEntry], recalled: &std::collections::HashSet<EventId>) {
    for e in entries.iter_mut() {
        if recalled.contains(&e.id) {
            e.recalled = true;
            // For OUR OWN recalled text messages, keep the original text re-editable
            // (WeChat's "re-edit"). Never expose a peer's recalled content, a file, or a
            // sticker (re-editing a sticker into the text box makes no sense).
            if e.from_me && e.file.is_none() && e.sticker.is_none() && !e.text.is_empty() {
                e.recalled_text = Some(std::mem::take(&mut e.text));
            }
            e.text = Vec::new();
            e.file = None;
            e.reply_to = None;
            e.sticker = None;
        }
    }
}

#[cfg(test)]
pub(in crate::node) fn decode_account_entry(plaintext: &[u8]) -> (EventId, MessageBody) {
    match DmEnvelope::decode(plaintext) {
        Some(env) => (EventId::new(env.msg_id), MessageBody::decode(&env.body)),
        None => (EventId::new([0u8; 32]), MessageBody::decode(plaintext)),
    }
}

/// Append-only authority can change an old row even when transcript bytes stay
/// unchanged. Inspect only accepted facts since the saved input watermark.
fn file_prefix_changed(
    conversation: ConversationId,
    prefix: crate::eventlog::repository::order::combined::HistoryAppendPrefix,
    stamp: crate::eventlog::repository::order::combined::HistoryInputStamp<'_>,
    files: &super::received_store::ReceivedStore,
    identities: &super::file_message_identity::IndexedFileMessageIdentities,
    book: &super::filebook::indexed::IndexedFileBook,
) -> Result<bool, crate::eventlog::LogError> {
    let mut after = prefix.file_offers;
    'offers: while after < stamp.file_offers {
        let page = book.historical_offers_after(after, 128)?;
        if page.is_empty() {
            break;
        }
        for offer in page {
            if offer.revision > stamp.file_offers {
                break 'offers;
            }
            after = offer.revision;
            if offer.ordinal <= prefix.after[2]
                && files
                    .header_by_ordinal(offer.ordinal)?
                    .is_some_and(|header| header.conversation == conversation)
            {
                return Ok(true);
            }
        }
    }
    let mut after = prefix.file_identities;
    while after < stamp.file_identities {
        let page = identities.accepted_page(conversation, after, stamp.file_identities, 128)?;
        if page.is_empty() {
            break;
        }
        for binding in page {
            after = binding.revision;
            for alias in identities.accepted_aliases(conversation, binding.logical)? {
                if files
                    .ordinal_for_event(conversation, alias)?
                    .is_some_and(|ordinal| ordinal <= prefix.after[2])
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}
