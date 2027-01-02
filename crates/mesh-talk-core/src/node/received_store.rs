//! On-demand received history and file aliases with exact durable identity checks.
use super::{
    received_log::ReceivedEntry,
    transcript_repository::{self as repository, *},
};
use crate::{
    eventlog::{
        LogError,
        event::{ConversationId, EventId},
    },
    identity::account::AccountPublic,
    storage::{
        profile::{
            context::ProfileStorage,
            participant::event_ownership::{self, ParticipantEventOwner},
        },
        record_log::EncryptedRecordLog,
    },
};
use std::{path::Path, sync::Arc};

struct EmptyIdentityScan {
    peer_host: Option<ConversationId>,
    personal_host: ConversationId,
    stamp: crate::storage::database::WorkStamp,
    next: Option<i64>,
}

pub(crate) struct ReceivedStore {
    empty_identity_scans: std::collections::VecDeque<EmptyIdentityScan>,
    repository: TranscriptRepository,
    reception_owner: Option<ParticipantEventOwner>,
    #[cfg(test)]
    fail_once_after: std::cell::Cell<Option<usize>>,
    #[cfg(test)]
    pub(super) fail_plaintext_install_for_test: bool,
}
fn decode(row: repository::StoredRow) -> Result<ReceivedEntry, LogError> {
    let id = row
        .header
        .key
        .as_slice()
        .try_into()
        .map_err(|_| repository::invalid("invalid received event id"))?;
    if row.header.sequence != 0 {
        return Err(repository::invalid("invalid received sequence"));
    }
    Ok(ReceivedEntry {
        event_id: EventId::new(id),
        conversation: row.header.conversation,
        from: row.sender,
        wall_clock: row.header.wall_clock,
        plaintext: row.plaintext,
    })
}
impl ReceivedStore {
    pub(crate) fn from_profile(
        profile: Arc<ProfileStorage>,
        path: &Path,
        password: &str,
    ) -> Result<Self, LogError> {
        Self::open(profile, path, password, false)
    }
    pub(crate) fn file_cards_from_profile(
        profile: Arc<ProfileStorage>,
        path: &Path,
        password: &str,
    ) -> Result<Self, LogError> {
        Self::open(profile, path, password, true)
    }
    fn open(
        profile: Arc<ProfileStorage>,
        path: &Path,
        password: &str,
        aliases: bool,
    ) -> Result<Self, LogError> {
        let kind = if aliases { FILES } else { RECEIVED };
        let repository =
            TranscriptRepository::open(profile, path, password, kind, |c, path, password| {
                let writer = EncryptedRecordLog::<ReceivedEntry>::open_with_visitor(
                    path,
                    password,
                    b"MTRECV",
                    |entry| {
                        TranscriptRepository::put_on(
                            c,
                            kind,
                            entry.conversation,
                            entry.event_id.as_bytes(),
                            entry.wall_clock,
                            0,
                            &entry.from,
                            &entry.plaintext,
                            aliases,
                            false,
                        )?;
                        Ok(())
                    },
                )?;
                writer.sync()
            })?;
        let reception_owner = repository.profile.database().read(|c| {
            let account: Vec<u8> = c.query_row(
                "SELECT account FROM participant_profile WHERE singleton=1",
                [],
                |row| row.get(0),
            )?;
            let loaded = AccountPublic {
                ed25519_pub: account
                    .try_into()
                    .map_err(|_| repository::invalid("invalid received producer account"))?,
            };
            match event_ownership::capture_event_owner_on(c, &loaded) {
                Ok(owner) => Ok(Some(owner)),
                Err(LogError::StaleCursor) => Ok(None),
                Err(error) => Err(error),
            }
        })?;
        Ok(Self {
            empty_identity_scans: Default::default(),
            repository,
            reception_owner,
            #[cfg(test)]
            fail_once_after: std::cell::Cell::new(None),
            #[cfg(test)]
            fail_plaintext_install_for_test: false,
        })
    }
    /// Migration may initialize this source before account adoption publishes.
    /// Only the authenticated final Node constructor may recapture its producer.
    pub(crate) fn recapture_reception_owner(
        &mut self,
        loaded: &AccountPublic,
    ) -> Result<(), LogError> {
        self.reception_owner = Some(self.repository.profile.database().read(|c| {
            self.repository.profile.check_participant_account_on(c)?;
            event_ownership::capture_event_owner_on(c, loaded)
        })?);
        Ok(())
    }
    pub(crate) fn check_reception_owner_on(
        &self,
        c: &rusqlite::Connection,
    ) -> Result<(), LogError> {
        self.repository.profile.check_participant_account_on(c)?;
        let owner = self.reception_owner.as_ref().ok_or(LogError::StaleCursor)?;
        event_ownership::check_event_owner_on(c, owner)
    }
    pub(crate) fn record_durable(&mut self, entry: &ReceivedEntry) -> Result<(), LogError> {
        if self.repository.kind == RECEIVED {
            self.check_write()?;
            let inserted = self.repository.profile.database().transaction(|c| {
                Self::install_received_on(
                    c,
                    entry,
                    None,
                    super::reception_effects::ReceptionKind::DirectMessage,
                )
            })?;
            self.note_channel_commit(usize::from(inserted));
            Ok(())
        } else {
            self.repository.put(
                entry.conversation,
                entry.event_id.as_bytes(),
                entry.wall_clock,
                0,
                &entry.from,
                &entry.plaintext,
                false,
                false,
            )
        }
    }
    /// Preflight body-free processing evidence without consuming a body-write
    /// fault hook. The outer channel transaction supplies the account fence.
    pub(crate) fn check_publication(&self) -> Result<(), LogError> {
        self.repository.check_publication()
    }
    /// Quiet receiver discovery validates the barrier; an actual install must
    /// independently pass check_write before its transaction.
    pub(crate) fn check_read_publication(&self) -> Result<(), LogError> {
        self.repository.check_read_publication()
    }
    pub(crate) fn check_write(&self) -> Result<(), LogError> {
        #[cfg(test)]
        self.check_failure_for_test()?;
        self.repository.check_write()
    }
    #[cfg(test)]
    fn check_failure_for_test(&self) -> Result<(), LogError> {
        if self.fail_plaintext_install_for_test {
            return Err(std::io::Error::other("injected plaintext install failure").into());
        }
        if let Some(remaining) = self.fail_once_after.get() {
            if remaining == 0 {
                self.fail_once_after.set(None);
                return Err(std::io::Error::other("injected receive projection failure").into());
            }
            self.fail_once_after.set(Some(remaining - 1));
        }
        Ok(())
    }
    /// Body-free processing evidence for a consumed channel message. The caller
    /// checks this store's publication barrier and commits its receiver state in
    /// the same transaction. This does not change the transcript revision.
    pub(crate) fn install_evidence_on(
        c: &rusqlite::Connection,
        conversation: ConversationId,
        event_id: EventId,
    ) -> Result<(), LogError> {
        c.execute(
            "INSERT OR IGNORE INTO transcript_received_evidence VALUES(?1,?2)",
            rusqlite::params![
                event_id.as_bytes().as_slice(),
                conversation.as_bytes().as_slice()
            ],
        )?;
        Ok(())
    }
    /// The channel owner holds this store and the profile transaction. Check the
    /// source barrier before entering it; update the cache only after COMMIT.
    pub(crate) fn install_channel_on(
        c: &rusqlite::Connection,
        entry: &ReceivedEntry,
        reception: Option<&super::reception_effects::ReceptionMetadata>,
    ) -> Result<bool, LogError> {
        Self::install_received_on(
            c,
            entry,
            reception,
            super::reception_effects::ReceptionKind::ChannelMessage,
        )
    }
    fn install_received_on(
        c: &rusqlite::Connection,
        entry: &ReceivedEntry,
        reception: Option<&super::reception_effects::ReceptionMetadata>,
        reception_kind: super::reception_effects::ReceptionKind,
    ) -> Result<bool, LogError> {
        let logical = super::dm_envelope::DmEnvelope::decode_ref(&entry.plaintext)
            .filter(|env| {
                super::conversation::account_conversation_id(
                    env.route.sender_account,
                    env.route.recipient_account,
                ) == entry.conversation
            })
            .map(|env| env.msg_id);
        let suppressed:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM transcript_suppression WHERE conversation=?1 AND (id=?2 OR id=?3))",rusqlite::params![entry.conversation.as_bytes().as_slice(),entry.event_id.as_bytes().as_slice(),logical.as_ref().map(|id|id.as_slice())],|r|r.get(0))?;
        if suppressed {
            Self::install_evidence_on(c, entry.conversation, entry.event_id)?;
            return Ok(false);
        }
        let inserted = TranscriptRepository::put_on(
            c,
            RECEIVED,
            entry.conversation,
            entry.event_id.as_bytes(),
            entry.wall_clock,
            0,
            &entry.from,
            &entry.plaintext,
            false,
            false,
        )?;
        if let Some(metadata) = reception {
            super::reception_effects::install_on(
                c,
                super::reception_effects::ReceptionSource {
                    kind: reception_kind,
                    conversation: entry.conversation,
                    event_id: entry.event_id,
                },
                metadata,
            )?;
        }
        Ok(inserted)
    }
    pub(crate) fn note_channel_commit(&mut self, inserted: usize) {
        self.repository.note_committed_inserts(inserted);
    }
    pub(crate) fn record_durable_with_reception(
        &mut self,
        entry: &ReceivedEntry,
        metadata: &super::reception_effects::ReceptionMetadata,
    ) -> Result<(), LogError> {
        if self.repository.kind != RECEIVED {
            return Err(repository::invalid(
                "DM reception requires message transcript owner",
            ));
        }
        self.check_write()?;
        let inserted = self.repository.profile.database().transaction(|c| {
            self.check_reception_owner_on(c)?;
            Self::install_received_on(
                c,
                entry,
                Some(metadata),
                super::reception_effects::ReceptionKind::DirectMessage,
            )
        })?;
        self.note_channel_commit(usize::from(inserted));
        if inserted {
            note_message_reception(entry, metadata, false, None);
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn record_file_alias_durable(
        &mut self,
        entry: &ReceivedEntry,
    ) -> Result<(), LogError> {
        if self.repository.kind != FILES {
            return Err(repository::invalid("file alias in message store"));
        }
        self.repository.put(
            entry.conversation,
            entry.event_id.as_bytes(),
            entry.wall_clock,
            0,
            &entry.from,
            &entry.plaintext,
            true,
            false,
        )
    }
    /// FILES plaintext, validated eligibility, exact processed evidence and host
    /// reception facts share the existing profile transaction. The journal may
    /// retire its intent only after this returns successfully.
    pub(crate) fn record_file_with_reception(
        &mut self,
        entry: &ReceivedEntry,
        original: Option<&crate::eventlog::Event>,
        metadata: Option<&super::reception_effects::ReceptionMetadata>,
    ) -> Result<(), LogError> {
        self.record_file_with_scopes(entry, original, metadata, &[])
    }
    pub(crate) fn record_file_with_scopes(
        &mut self,
        entry: &ReceivedEntry,
        original: Option<&crate::eventlog::Event>,
        metadata: Option<&super::reception_effects::ReceptionMetadata>,
        scopes: &[&crate::eventlog::Event],
    ) -> Result<(), LogError> {
        if self.repository.kind != FILES {
            return Err(repository::invalid("file reception requires FILES owner"));
        }
        self.check_write()?;
        let (inserted, manifest) = self.repository.profile.database().transaction(|c| {
            self.check_reception_owner_on(c)?;
            let stored;
            let original = match original {
                Some(original) => original,
                None => {
                    stored = super::account_file_repository::IndexedAccountFileProofs::get_on(
                        c,
                        &entry.event_id,
                    )?
                    .ok_or_else(|| repository::invalid("file reception has no signed proof"))?;
                    &stored
                }
            };
            let (inserted, manifest) = Self::install_file_on(c, entry, original, metadata)?;
            if !scopes.is_empty() {
                for scope in scopes {
                    if scope.kind != crate::eventlog::EventKind::FileManifest
                        || scope.author != original.author
                        || !scope.verify_integrity()
                        || !scope.verify_signature()
                    {
                        return Err(repository::invalid("invalid sent manifest scope"));
                    }
                    super::filebook::scopes::IndexedManifestScopes::put_on(
                        c,
                        &super::privacy_runtime::StoredManifestScope {
                            file: manifest.file_conv(),
                            parent: scope.conversation_id,
                            author: scope.author,
                            event: scope.id,
                        },
                    )?;
                }
            }
            Ok((inserted, manifest))
        })?;
        self.note_channel_commit(usize::from(inserted));
        if inserted && let Some(metadata) = metadata {
            note_message_reception(entry, metadata, false, Some(&manifest));
        }
        Ok(())
    }
    /// The channel owner calls this after its receiver CAS and before batch
    /// progress, all in one transaction. Return the validated manifest alongside
    /// whether a row was inserted so consumers can reuse the parsed result.
    pub(crate) fn install_file_on(
        c: &rusqlite::Connection,
        entry: &ReceivedEntry,
        original: &crate::eventlog::Event,
        metadata: Option<&super::reception_effects::ReceptionMetadata>,
    ) -> Result<(bool, crate::file::AnyManifest), LogError> {
        let manifest = super::files::eligible_manifest_row(entry, Some(original), None)
            .ok_or_else(|| LogError::AdmissionRejected("invalid signed file reception".into()))?;
        if super::file_message_identity::IndexedFileMessageIdentities::row_suppressed_on(c, entry)?
        {
            super::filebook::indexed::mark_processed_on(c, entry.event_id)?;
            return Ok((false, manifest));
        }
        let inserted = TranscriptRepository::put_on(
            c,
            FILES,
            entry.conversation,
            entry.event_id.as_bytes(),
            entry.wall_clock,
            0,
            &entry.from,
            &entry.plaintext,
            true,
            false,
        )?;
        super::filebook::indexed::install_on(c, entry, original)?;
        if let Some(metadata) = metadata {
            super::reception_effects::install_on(
                c,
                super::reception_effects::ReceptionSource {
                    kind: super::reception_effects::ReceptionKind::File,
                    conversation: entry.conversation,
                    event_id: entry.event_id,
                },
                metadata,
            )?;
        }
        Ok((inserted, manifest))
    }
    pub(crate) fn record(
        &mut self,
        conversation: ConversationId,
        from: String,
        wall_clock: u64,
        plaintext: &[u8],
        event_id: EventId,
    ) -> Result<(), LogError> {
        #[cfg(test)]
        self.check_failure_for_test()?;
        self.repository.put(
            conversation,
            event_id.as_bytes(),
            wall_clock,
            0,
            &from,
            plaintext,
            false,
            true,
        )
    }
    pub(crate) fn contains(&self, id: EventId) -> Result<bool, LogError> {
        self.repository.contains(None, id.as_bytes())
    }
    pub(crate) fn processed(&self, id: EventId) -> Result<bool, LogError> {
        self.repository
            .profile
            .database()
            .read(|c| Self::processed_on(c, id))
    }
    pub(crate) fn processed_on(c: &rusqlite::Connection, id: EventId) -> Result<bool, LogError> {
        Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM transcript_received_evidence WHERE id=?1)",
            [id.as_bytes().as_slice()],
            |r| r.get(0),
        )?)
    }
    pub(crate) fn contains_in(
        &self,
        conversation: &ConversationId,
        id: EventId,
    ) -> Result<bool, LogError> {
        self.repository.contains(Some(conversation), id.as_bytes())
    }
    pub(crate) fn account_entry(
        &self,
        conversation: &ConversationId,
        id: EventId,
    ) -> Result<Option<ReceivedEntry>, LogError> {
        self.repository
            .lookup_logical(conversation, id)?
            .map(decode)
            .transpose()
    }
    #[track_caller]
    pub(crate) fn entry(&self, id: EventId) -> Result<Option<ReceivedEntry>, LogError> {
        self.repository
            .lookup(None, id.as_bytes())?
            .map(decode)
            .transpose()
    }
    #[track_caller]
    pub(crate) fn entry_in(
        &self,
        conversation: &ConversationId,
        id: EventId,
    ) -> Result<Option<ReceivedEntry>, LogError> {
        self.repository
            .lookup(Some(conversation), id.as_bytes())?
            .map(decode)
            .transpose()
    }
    pub(crate) fn headers_in(
        &self,
        conversation: &ConversationId,
        ids: &[EventId],
    ) -> Result<Vec<Option<TranscriptHeader>>, LogError> {
        self.repository.lookup_headers(conversation, ids)
    }
    pub(crate) fn populated_file_hosts(
        &self,
        hosts: &[ConversationId],
    ) -> Result<Vec<ConversationId>, LogError> {
        self.repository.populated_file_hosts(hosts)
    }
    pub(crate) fn file_headers(
        &self,
        file: &ConversationId,
        after: Option<i64>,
        limit: TranscriptPageLimit,
    ) -> Result<TranscriptScanPage<TranscriptHeader>, LogError> {
        self.repository.file_headers(file, after, limit)
    }
    pub(crate) fn ordinal_for_event(
        &self,
        conversation: ConversationId,
        id: EventId,
    ) -> Result<Option<i64>, LogError> {
        self.repository.ordinal_for_key(conversation, id.as_bytes())
    }
    pub(crate) fn header_by_ordinal(
        &self,
        ordinal: i64,
    ) -> Result<Option<TranscriptHeader>, LogError> {
        self.repository.header_by_ordinal(ordinal)
    }
    pub(crate) fn row_by_ordinal(&self, ordinal: i64) -> Result<Option<ReceivedEntry>, LogError> {
        self.repository
            .row_by_ordinal(ordinal)?
            .map(decode)
            .transpose()
    }
    pub(crate) fn header_reverse_scan_page(
        &self,
        conversation: &ConversationId,
        before: Option<i64>,
        limit: TranscriptPageLimit,
    ) -> Result<TranscriptScanPage<TranscriptHeader>, LogError> {
        self.repository
            .header_reverse_scan_page(conversation, before, limit)
    }
    pub(crate) fn header_scan_page(
        &self,
        conversation: Option<&ConversationId>,
        after: Option<i64>,
        limit: TranscriptPageLimit,
    ) -> Result<TranscriptScanPage<TranscriptHeader>, LogError> {
        self.repository.header_scan_page(conversation, after, limit)
    }
    pub(crate) fn account_routes_page(
        &self,
        after: Option<ConversationId>,
        limit: usize,
    ) -> Result<Vec<(ConversationId, Option<super::DmRoute>)>, LogError> {
        self.repository.account_routes_page(after, limit)
    }
    pub(crate) fn conversation_revision(
        &self,
        conversation: &ConversationId,
    ) -> Result<u64, LogError> {
        self.repository.conversation_revision(conversation)
    }
    pub(super) fn authored_manifest_page(
        &self,
        sender: &str,
        after: Option<i64>,
        limit: TranscriptPageLimit,
    ) -> Result<TranscriptScanPage<(i64, EventId, ConversationId)>, LogError> {
        self.repository.authored_manifest_page(sender, after, limit)
    }
    /// Advance across the original bounded archive page, including rows already
    /// repaired. Only plausible missing identities need a manifest body.
    pub(super) fn missing_file_identity_page(
        &mut self,
        peer_host: Option<&ConversationId>,
        personal_host: ConversationId,
        after: Option<i64>,
        limit: TranscriptPageLimit,
    ) -> Result<TranscriptScanPage<ReceivedEntry>, LogError> {
        if self.repository.kind != FILES {
            return Err(repository::invalid(
                "identity repair requires file transcript",
            ));
        }
        let stamp = self.repository.profile.database().work_hint_stamp()?;
        let prior = self
            .empty_identity_scans
            .iter()
            .position(|scan| {
                scan.personal_host == personal_host && scan.peer_host.as_ref() == peer_host
            })
            .and_then(|index| self.empty_identity_scans.remove(index))
            .filter(|scan| Some(scan.stamp) == stamp);
        let contiguous = match prior {
            Some(scan) if scan.next.is_none() => {
                self.empty_identity_scans.push_back(scan);
                return Ok(TranscriptScanPage {
                    rows: Vec::new(),
                    next: None,
                });
            }
            Some(scan) => after.is_none() || scan.next == after,
            None => after.is_none(),
        };
        let page = self.repository.profile.database().read(|c| {
            let (headers, more) = self.repository.select_scan_on(c, None, after, limit)?;
            let next = if more {
                headers.last().map(|h| h.ordinal)
            } else {
                None
            };
            let mut rows = Vec::new();
            for header in headers {
                if header.file_conversation.is_none()
                    || header.conversation == personal_host
                    || peer_host.is_some_and(|target| header.conversation != *target)
                {
                    continue;
                }
                let id = EventId::new(
                    header
                        .key
                        .as_slice()
                        .try_into()
                        .map_err(|_| repository::invalid("invalid received event id"))?,
                );
                if !super::file_message_identity::IndexedFileMessageIdentities::contains_on(
                    c,
                    header.conversation,
                    id,
                )? {
                    rows.push(decode(self.repository.load_on(c, header)?)?);
                }
            }
            Ok(TranscriptScanPage { rows, next })
        })?;
        // Only a contiguous empty prefix can qualify EOF. A page with a live
        // candidate stays retryable even when the caller later rejects its body.
        if contiguous
            && page.rows.is_empty()
            && let Some(stamp) = stamp
        {
            if self.empty_identity_scans.len() == 16 {
                self.empty_identity_scans.pop_front();
            }
            self.empty_identity_scans.push_back(EmptyIdentityScan {
                peer_host: peer_host.copied(),
                personal_host,
                stamp,
                next: page.next,
            });
        }
        Ok(page)
    }
    pub(crate) fn scan_page(
        &self,
        conversation: Option<&ConversationId>,
        after: Option<i64>,
        limit: TranscriptPageLimit,
    ) -> Result<TranscriptScanPage<ReceivedEntry>, LogError> {
        let page = self.repository.scan_page(conversation, after, limit)?;
        Ok(TranscriptScanPage {
            rows: page
                .rows
                .into_iter()
                .map(decode)
                .collect::<Result<_, _>>()?,
            next: page.next,
        })
    }
    #[cfg(test)]
    pub(crate) fn visit(
        &self,
        conversation: Option<&ConversationId>,
        mut visit: impl FnMut(&ReceivedEntry) -> Result<bool, LogError>,
    ) -> Result<(), LogError> {
        let mut cursor = None;
        loop {
            let page = self.scan_page(conversation, cursor, TranscriptPageLimit::default())?;
            for row in &page.rows {
                if !visit(row)? {
                    return Ok(());
                }
            }
            let Some(next) = page.next else { return Ok(()) };
            cursor = Some(next);
        }
    }
    pub(crate) fn remove_exact(
        &mut self,
        conversation: ConversationId,
        id: EventId,
    ) -> Result<usize, LogError> {
        match self
            .repository
            .ordinal_for_key(conversation, id.as_bytes())?
        {
            Some(ordinal) => self.repository.remove_ordinals(&[ordinal]),
            None => Ok(0),
        }
    }
    pub(crate) fn remove_ordinals(&mut self, ordinals: &[i64]) -> Result<usize, LogError> {
        self.repository.remove_ordinals(ordinals)
    }
    #[cfg(test)]
    pub(crate) fn remove_where(
        &mut self,
        mut predicate: impl FnMut(&ReceivedEntry) -> bool,
    ) -> Result<usize, LogError> {
        self.repository
            .remove_where(|row| Ok(predicate(&decode(row)?)))
    }
    #[cfg(test)]
    pub(crate) fn count(&self, conversation: Option<&ConversationId>) -> Result<usize, LogError> {
        self.repository.count(conversation)
    }
    #[cfg(test)]
    pub(crate) fn usage(&self) -> Result<TranscriptUsage, LogError> {
        self.repository.usage()
    }
    #[cfg(test)]
    pub(crate) fn conversation_page(
        &self,
        after: Option<ConversationId>,
        limit: usize,
    ) -> Result<Vec<ConversationId>, LogError> {
        self.repository.conversation_page(after, limit)
    }
    pub(crate) fn deadline_page(
        &self,
        before: Option<u64>,
        after: Option<TranscriptDeadlineCursor>,
        limit: usize,
    ) -> Result<Vec<TranscriptDeadline>, LogError> {
        let rows = self.repository.deadline_page(before, after, limit)?;
        #[cfg(test)]
        deadline_observations::ROWS.with(|count| count.set(count.get() + rows.len()));
        Ok(rows)
    }
    pub(crate) fn revision(&self) -> u64 {
        self.repository.revision()
    }
    pub(crate) fn rewrite_revision(&self) -> u64 {
        self.repository.rewrite_revision()
    }
    #[cfg(test)]
    pub(crate) fn body_reads(&self) -> usize {
        self.repository.body_reads()
    }
    #[cfg(test)]
    pub(crate) fn fail_appends_for_test(&mut self, enabled: bool) -> std::io::Result<()> {
        self.repository.fail_appends_for_test(enabled)
    }
    #[cfg(test)]
    pub(crate) fn fail_once_after_for_test(&mut self, successful: usize) {
        self.fail_once_after.set(Some(successful));
    }
}

// Explicit fixture materialization only. Production callers use owned lookups
// and bounded pages; these compatibility names do not exist in release builds.
#[cfg(test)]
impl ReceivedStore {
    pub(crate) fn entries_ref(&self, conversation: &ConversationId) -> Vec<ReceivedEntry> {
        let mut rows = Vec::new();
        self.visit(Some(conversation), |row| {
            rows.push(row.clone());
            Ok(true)
        })
        .expect("fixture transcript read");
        rows
    }
    pub(crate) fn entries(&self, conversation: &ConversationId) -> Vec<ReceivedEntry> {
        let mut rows = self.entries_ref(conversation);
        rows.sort_by_key(|entry| entry.wall_clock);
        rows
    }
}

#[cfg(test)]
impl ReceivedStore {
    pub(crate) fn conversations(&self) -> Vec<ConversationId> {
        let mut cursor = None;
        let mut result = Vec::new();
        loop {
            let page = self
                .conversation_page(cursor, 128)
                .expect("fixture conversations");
            if page.is_empty() {
                return result;
            }
            cursor = page.last().copied();
            result.extend(page);
        }
    }
}

pub(in crate::node) fn note_message_reception(
    entry: &ReceivedEntry,
    metadata: &super::reception_effects::ReceptionMetadata,
    group: bool,
    manifest: Option<&crate::file::AnyManifest>,
) {
    use super::reception_effects::ArrivalKind;
    use crate::transport::diagnostics::{self, ContentKind};

    if !diagnostics::observing_messages() {
        return;
    }
    // Keep decoding outside the diagnostics lock; no work when the lease is off.
    if metadata.own_device || metadata.arrival_kind == ArrivalKind::HistorySync {
        diagnostics::record_message(|metrics| {
            let counter = if metadata.own_device {
                &mut metrics.own_device_sync
            } else {
                &mut metrics.history_sync
            };
            *counter = counter.saturating_add(1);
        });
        return;
    }
    let (kind, size) = if let Some(manifest) = manifest {
        let kind = if super::media_store::manifest_is_media(manifest) {
            ContentKind::Media
        } else {
            ContentKind::Attachment
        };
        (kind, manifest.original_size())
    } else {
        let envelope = (!group)
            .then(|| super::DmEnvelope::decode(&entry.plaintext))
            .flatten();
        let bytes = envelope
            .as_ref()
            .map_or(entry.plaintext.as_slice(), |envelope| {
                envelope.body.as_slice()
            });
        let body = super::MessageBody::decode(bytes);
        if let Some(sticker) = body.sticker {
            (ContentKind::Sticker, sticker.len() as u64)
        } else {
            (ContentKind::Text, body.text.len() as u64)
        }
    };
    diagnostics::record_message(|metrics| {
        if metadata.arrival_kind == ArrivalKind::CatchUp {
            metrics.catch_up = metrics.catch_up.saturating_add(1);
        }
        metrics.received(group, kind, size);
    });
}

#[cfg(test)]
pub(in crate::node) mod deadline_observations {
    std::thread_local! { pub static ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
}
