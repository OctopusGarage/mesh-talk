//! Persistent archive selectors. Only a bounded selected page hydrates message bodies.
use super::*;
use crate::eventlog::LogError;
use crate::node::transcript_repository::{FILES, RECEIVED, SENT, TranscriptPageLimit};
use rusqlite::{OptionalExtension, params};

#[cfg(test)]
#[path = "read_entitlement_tests.rs"]
mod read_entitlement_tests;

/// The public lifetime behind an export, independent of a borrowed directory row.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct PrivateChannelScope {
    channel: ConversationId,
    genesis_owner: String,
    membership: EventId,
    acceptance: Option<EventId>,
    authority: Option<EventId>,
    epoch: u64,
}

const SCHEMA: &str = "
CREATE TABLE account_archive_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),token BLOB NOT NULL,ready INTEGER NOT NULL CHECK(ready IN(0,1)),digest_xor BLOB NOT NULL CHECK(length(digest_xor)=32),records INTEGER NOT NULL CHECK(records>=0),sent_cursor INTEGER NOT NULL,received_cursor INTEGER NOT NULL,file_cursor INTEGER NOT NULL,deadline BLOB CHECK(deadline IS NULL OR length(deadline)=8));
CREATE TABLE account_archive_rows(tag INTEGER NOT NULL CHECK(tag BETWEEN 0 AND 2),id BLOB NOT NULL CHECK(length(id)=32),kind INTEGER NOT NULL CHECK(kind BETWEEN 1 AND 3),ordinal INTEGER NOT NULL REFERENCES transcript_rows(ordinal) ON DELETE CASCADE,conversation BLOB NOT NULL CHECK(length(conversation)=32),peer TEXT,charge INTEGER NOT NULL CHECK(charge>0),PRIMARY KEY(tag,id)) WITHOUT ROWID;
";
fn digest(xor: [u8; 32], count: u64) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"mesh-talk-history-digest-v2");
    h.update(xor);
    h.update(count.to_be_bytes());
    h.finalize().into()
}
pub(super) fn empty_history_digest() -> [u8; 32] {
    digest([0; 32], 0)
}
type AccountExportPage = (
    Vec<HistoryRecord>,
    Option<HistoryCursor>,
    [u8; 32],
    (u64, [u8; 32]),
);
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ArchiveKey {
    owner: String,
    history: bool,
    files: bool,
    version: u16,
    revisions: [u64; 11],
    channels: Vec<ConversationId>,
    channel_scopes: Vec<PrivateChannelScope>,
    accounts: Vec<String>,
    controls: (u64, [u8; 32]),
    recalls: u64,
    file_eligibility: u64,
}
impl ArchiveKey {
    fn accepts_append_only_change(&self, current: &Self) -> bool {
        self.owner == current.owner
            && self.history == current.history
            && self.files == current.files
            && self.version == current.version
            && self.channels == current.channels
            && self.channel_scopes == current.channel_scopes
            && self.accounts == current.accounts
            && self.controls == current.controls
            && self.recalls == current.recalls
            && self.file_eligibility == current.file_eligibility
            && self.revisions[3..] == current.revisions[3..]
    }
    fn token(&self) -> Result<Vec<u8>, LogError> {
        bincode::serialize(self).map_err(|_| LogError::CorruptFile("invalid archive key".into()))
    }
}
#[derive(Default)]
pub(in crate::node) struct ArchiveCache {
    initialized: bool,
    #[cfg(test)]
    pub(super) builds: usize,
    #[cfg(test)]
    pub(super) scanned_rows: usize,
    #[cfg(test)]
    pub(super) page_fullscan_steps: i32,
    #[cfg(test)]
    pub(super) page_source_checks: usize,
    #[cfg(test)]
    pub(super) page_selections: usize,
}
#[derive(Clone)]
struct ArchiveRow {
    key: HistoryCursor,
    kind: i64,
    ordinal: i64,
    conversation: ConversationId,
    peer: Option<String>,
    charge: usize,
}
impl Node {
    /// The paired full identity remains necessary even when this sibling has no
    /// physical membership in the exported channel. A known binding replacement
    /// wins over its retained pairing certificate.
    fn retained_private_account_announcement(
        &self,
        device: &PublicIdentity,
    ) -> Option<crate::discovery::Announce> {
        // Do not use historical_author: its visibility filter can hide the very
        // replacement proof which must invalidate an old pairing certificate.
        let authenticated = {
            self.privacy
                .state
                .read()
                .expect("privacy lock not poisoned")
                .as_ref()
                .and_then(|state| state.proofs.by_author(&device.ed25519_pub))
        };
        authenticated.or_else(|| {
            self.roster
                .lock()
                .expect("roster lock not poisoned")
                .historical_by_author(&device.ed25519_pub)
        })
    }
    pub(super) fn account_private_sibling_current(&self, requester: &PublicIdentity) -> bool {
        self.certified_sibling(requester)
            && self
                .retained_private_account_announcement(requester)
                .is_none_or(|proof| {
                    proof.public() == *requester
                        && proof.valid_presence()
                        && !proof.post_office
                        && self.account_group_binding_current(&proof)
                })
    }
    /// Outbound and pooled channels need not repeat an inline announcement.
    /// Its independently signed retained proof still has to match the exact
    /// authenticated Noise peer and this account's current binding.
    pub(super) fn account_private_source_announcement(
        &self,
        source: &PublicIdentity,
    ) -> Option<crate::discovery::Announce> {
        if !self.certified_sibling(source) {
            return None;
        }
        self.retained_private_account_announcement(source)
            .filter(|proof| {
                proof.public() == *source
                    && proof.valid_presence()
                    && !proof.post_office
                    && self.account_group_binding_current(proof)
            })
    }

    fn private_channel_source_scope(
        &self,
        channel: ConversationId,
        source: &crate::discovery::Announce,
        require_sharing: bool,
    ) -> Result<Option<PrivateChannelScope>, NodeError> {
        if source.post_office
            || !source.valid_presence()
            || !self.account_group_binding_current(source)
        {
            return Ok(None);
        }
        // Only the established genesis pin is read from the mutable book. Roles,
        // acceptance, departures, epochs and sharing come from signed events.
        let pin = self
            .channels
            .lock()
            .expect("channels mutex not poisoned")
            .state(&channel)
            .map(|state| state.genesis_owner().to_owned());
        let log = self.log.lock().expect("log mutex not poisoned");
        let projection = self.account_group_projection_with_log(&log, channel)?;
        let binding = self.channel_checkpoints.source_binding(channel)?;
        let Some(state) = projection.state.as_ref() else {
            return Ok(None);
        };
        let public = source.public();
        if state.is_dissolved()
            || pin.is_some_and(|pin| pin != state.genesis_owner())
            || !state.members().contains(&public)
            || !state.is_accepted_member(&public.user_id())
        {
            return Ok(None);
        }
        let (membership, acceptance) = if projection.authority.current_event().is_some() {
            let Some(grant) = projection.authority.grant_for_device(&public, source) else {
                return Ok(None);
            };
            (grant.membership_event, grant.acceptance_event)
        } else {
            let Some(member) = projection
                .accepted
                .iter()
                .find(|member| member.public == public)
            else {
                return Ok(None);
            };
            (member.membership_event, member.acceptance_event)
        };
        if require_sharing {
            let Some(binding) = binding.as_ref() else {
                return Err(crate::eventlog::LogError::StaleCursor.into());
            };
            if !self
                .channel_checkpoints
                .replica_enabled_at(binding, &public.user_id())?
            {
                return Ok(None);
            }
        }
        if let Some(binding) = binding {
            self.channel_checkpoints.check_source(&binding)?;
        }
        Ok(Some(PrivateChannelScope {
            channel,
            genesis_owner: state.genesis_owner().to_owned(),
            membership,
            acceptance,
            authority: projection.authority.current_event(),
            epoch: state.epoch(),
        }))
    }

    fn account_private_archive_scopes(
        &self,
        requester: &PublicIdentity,
    ) -> Result<Vec<PrivateChannelScope>, NodeError> {
        if !self.account_private_sibling_current(requester) {
            return Ok(Vec::new());
        }
        let ids = self
            .channels
            .lock()
            .expect("channels mutex not poisoned")
            .channel_ids();
        let source = self.own_group_proof();
        let mut scopes = Vec::new();
        for channel in ids {
            if let Some(scope) = self.private_channel_source_scope(channel, &source, true)? {
                scopes.push(scope);
            }
        }
        scopes.sort_by_key(|scope| *scope.channel.as_bytes());
        Ok(scopes)
    }

    pub(super) fn account_private_channel_export_scope(
        &self,
        channel: ConversationId,
        requester: &PublicIdentity,
    ) -> Result<Option<PrivateChannelScope>, NodeError> {
        if !self.account_private_sibling_current(requester) {
            return Ok(None);
        }
        self.private_channel_source_scope(channel, &self.own_group_proof(), true)
    }

    pub(super) fn account_private_channel_export_allowed(
        &self,
        channel: ConversationId,
        requester: &PublicIdentity,
    ) -> bool {
        self.account_private_sibling_current(requester)
            && self
                .private_channel_source_scope(channel, &self.own_group_proof(), true)
                .is_ok_and(|scope| scope.is_some())
    }

    /// Private pages attest to the source's observations; they do not install
    /// membership or keys. A current public negative always defeats a retained
    /// positive source head. A reference without that DAG uses the existing
    /// validated account-role source boundary, never inventory display facts.
    pub(super) fn account_private_channel_import_allowed(
        &self,
        channel: ConversationId,
        source: &crate::discovery::Announce,
    ) -> bool {
        let public = source.public();
        if source.post_office
            || !source.valid_presence()
            || !self.certified_sibling(&public)
            || !self.account_group_binding_current(source)
        {
            return false;
        }
        let has_public_state = self
            .account_group_projection(channel)
            .is_ok_and(|projection| projection.state.is_some());
        if has_public_state {
            return self
                .private_channel_source_scope(channel, source, false)
                .is_ok_and(|scope| scope.is_some());
        }
        use super::super::account_group::AccountGroupRole;
        self.account_group_access(channel).is_ok_and(|access| {
            matches!(
                access.role,
                AccountGroupRole::Member | AccountGroupRole::Owner
            ) && access.sources.iter().any(|candidate| {
                candidate.device == public
                    && matches!(
                        candidate.role,
                        AccountGroupRole::Member | AccountGroupRole::Owner
                    )
            })
        })
    }

    fn archive_key(
        &self,
        requester: &PublicIdentity,
        history: bool,
        files: bool,
        version: AccountSyncVersion,
    ) -> Result<ArchiveKey, NodeError> {
        let channel_scopes = self.account_private_archive_scopes(requester)?;
        let channels = channel_scopes.iter().map(|scope| scope.channel).collect();
        let file_eligibility = self
            .files
            .lock()
            .expect("file book mutex")
            .clone()
            .revision()?;
        // Attachment commits own policy before inspecting these sidecars. Do
        // not retain a sidecar while waiting for that same policy mutex. The
        // selected page revalidates this revision with the complete archive key.
        let policy_revision = {
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                "archive_policy_snapshot_begin".into()
            });
            self.device_sync_policy_snapshot().1
        };
        // Identity imports retain proofs while examining file sidecars.
        // Snapshot and release proofs before taking any sidecar guard too.
        let proof_revision = {
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                "archive_file_proofs_snapshot_begin".into()
            });
            self.account_file_proofs
                .lock()
                .expect("proofs mutex")
                .revision()?
        };
        let sent = self.sentlog.lock().expect("sent mutex");
        let received = self.received.lock().expect("received mutex");
        let file = self.received_files.lock().expect("files mutex");
        // A temporary inside the revision array would retain suppression until
        // after identity acquisition, reversing file visibility's identity →
        // suppression order. A separate statement retires this guard first.
        let suppression_revision = self
            .account_suppression
            .lock()
            .expect("suppression mutex")
            .len()? as u64;
        let recovered_revision = self
            .recovered_sent_ids
            .lock()
            .expect("recovered mutex")
            .as_ref()
            .map(|r| r.revision())
            .transpose()?
            .unwrap_or(0);
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            "archive_file_identities_snapshot_begin".into()
        });
        let identity_revision = self
            .file_message_identities
            .lock()
            .expect("identities mutex")
            .revision()?;
        let revisions = [
            sent.revision(),
            received.revision(),
            file.revision(),
            policy_revision,
            suppression_revision,
            sent.rewrite_revision(),
            received.rewrite_revision(),
            file.rewrite_revision(),
            recovered_revision,
            identity_revision,
            proof_revision,
        ];
        drop(file);
        drop(received);
        drop(sent);
        Ok(ArchiveKey {
            owner: self.account_id(),
            history,
            files,
            version: version.number(),
            revisions,
            channels,
            channel_scopes,
            accounts: if files {
                self.known_account_ids()?
            } else {
                Vec::new()
            },
            controls: self.private_dm_control_revision(),
            recalls: self.recalls.lock().expect("recalls mutex").revision(),
            file_eligibility,
        })
    }
    fn initialize_archive(&self) -> Result<(), LogError> {
        self.storage.database().transaction(|c| {
            let present: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='account_archive_state')",
                [],
                |r| r.get(0),
            )?;
            if !present {
                c.execute_batch(SCHEMA)?;
            }
            crate::storage::profile::manifest::validate_ddl(c, SCHEMA)
        })
    }
    fn reset_archive(&self, token: &[u8]) -> Result<(), LogError> {
        // Invalidate the old ready generation before its first bounded delete;
        // an interrupted retirement must never expose a partially erased index.
        self.storage.database().transaction(|c| {
            c.execute(
                "UPDATE account_archive_state SET ready=0 WHERE singleton=1",
                [],
            )?;
            Ok(())
        })?;
        // Retiring an interrupted derived build never holds the full selector set in memory.
        loop {
            let n=self.storage.database().transaction(|c|Ok(c.execute("DELETE FROM account_archive_rows WHERE (tag,id) IN(SELECT tag,id FROM account_archive_rows ORDER BY tag,id LIMIT 128)",[])?))?;
            if n == 0 {
                break;
            }
        }
        self.storage.database().transaction(|c|{c.execute("INSERT OR REPLACE INTO account_archive_state VALUES(1,?1,0,zeroblob(32),0,0,0,0,NULL)",[token])?;Ok(())})
    }
    fn offer_archive_row(&self, row: &ArchiveRow, deadline: Option<u64>) -> Result<(), LogError> {
        self.storage.database().transaction(|c|{
        let inserted=c.execute("INSERT OR IGNORE INTO account_archive_rows VALUES(?1,?2,?3,?4,?5,?6,?7)",params![row.key.tag,row.key.id.as_slice(),row.kind,row.ordinal,row.conversation.as_bytes().as_slice(),row.peer,row.charge as i64])?;
        if inserted>0 {let mut xor:[u8;32]=c.query_row("SELECT digest_xor FROM account_archive_state WHERE singleton=1",[],|r|r.get::<_,Vec<u8>>(0))?.try_into().map_err(|_|LogError::CorruptFile("invalid archive digest".into()))?;let mut hash=Sha256::new();hash.update(b"mesh-talk-history-record-v2");hash.update([row.key.tag]);hash.update(row.key.id);for(a,b)in xor.iter_mut().zip(hash.finalize()){*a^=b;}let deadline=deadline.map(u64::to_be_bytes);c.execute("UPDATE account_archive_state SET digest_xor=?1,records=records+1,deadline=CASE WHEN ?2 IS NOT NULL AND (deadline IS NULL OR ?2<deadline) THEN ?2 ELSE deadline END WHERE singleton=1",params![xor.as_slice(),deadline.as_ref().map(|d|d.as_slice())])?;}Ok(())
    })
    }
    fn build_archive_index(
        &self,
        key: &ArchiveKey,
        cache: &mut ArchiveCache,
    ) -> Result<(), NodeError> {
        let file_book = self.files.lock().expect("file book mutex").clone();
        let own = self.account_id();
        let mut hosts: HashMap<_, Option<String>> =
            key.channels.iter().map(|id| (*id, None)).collect();
        if key.version == 2 {
            hosts.insert(account_conversation_id(&own, &own), Some(own.clone()));
        }
        for account in &key.accounts {
            hosts.insert(
                account_conversation_id(&own, account),
                Some(account.clone()),
            );
        }
        for (kind, column) in [
            (SENT, "sent_cursor"),
            (RECEIVED, "received_cursor"),
            (FILES, "file_cursor"),
        ] {
            if (kind == FILES && !key.files) || (kind != FILES && !key.history) {
                continue;
            }
            let mut after = self.storage.database().read(|c| {
                Ok(c.query_row(
                    &format!("SELECT {column} FROM account_archive_state WHERE singleton=1"),
                    [],
                    |r| r.get::<_, i64>(0),
                )?)
            })?;
            loop {
                let page = match kind {
                    SENT => self.sentlog.lock().expect("sent mutex").header_scan_page(
                        None,
                        Some(after),
                        TranscriptPageLimit::default(),
                    )?,
                    RECEIVED => self
                        .received
                        .lock()
                        .expect("received mutex")
                        .header_scan_page(None, Some(after), TranscriptPageLimit::default())?,
                    _ => self
                        .received_files
                        .lock()
                        .expect("files mutex")
                        .header_scan_page(None, Some(after), TranscriptPageLimit::default())?,
                };
                if page.rows.is_empty() {
                    break;
                }
                for header in page.rows {
                    after = header.ordinal;
                    #[cfg(test)]
                    {
                        cache.scanned_rows += 1;
                    }
                    if header.body_bytes == 0 || header.body_bytes > MAX_RECORD {
                        continue;
                    }
                    let mut row = ArchiveRow {
                        key: HistoryCursor {
                            tag: 0,
                            id: [0; 32],
                        },
                        kind,
                        ordinal: header.ordinal,
                        conversation: header.conversation,
                        peer: None,
                        charge: header
                            .body_bytes
                            .saturating_add(header.sender_bytes)
                            .saturating_mul(3)
                            .saturating_add(1024),
                    };
                    if kind == FILES {
                        if !file_book.eligible_ordinal(header.ordinal)? {
                            continue;
                        }
                        row.charge = MAX_RECORD * 3 + 32 * 1024;
                        let Some(peer) = hosts.get(&header.conversation) else {
                            continue;
                        };
                        row.peer = peer.clone();
                        row.key.tag = 2;
                        row.key.id =
                            header.key.as_slice().try_into().map_err(|_| {
                                LogError::CorruptFile("invalid file selector".into())
                            })?;
                    } else if let Some(id) = header.logical_id {
                        row.key.id = *id.as_bytes();
                    } else if key.channels.contains(&header.conversation) {
                        row.key.tag = 1;
                        row.key.id = if kind == SENT {
                            *self.sent_header_identity(&header)?.as_bytes()
                        } else {
                            header.key.as_slice().try_into().map_err(|_| {
                                LogError::CorruptFile("invalid received selector".into())
                            })?
                        };
                        if row.key.id == [0; 32] {
                            continue;
                        }
                    } else {
                        continue;
                    }
                    if self.materialize_archive_row(&row)?.is_some() {
                        self.offer_archive_row(&row, header.deadline)?;
                    }
                }
                self.storage.database().transaction(|c| {
                    c.execute(
                        &format!("UPDATE account_archive_state SET {column}=?1 WHERE singleton=1"),
                        [after],
                    )?;
                    Ok(())
                })?;
            }
        }
        #[cfg(not(test))]
        let _ = cache;
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn prepare_account_export(
        &self,
        requester: &PublicIdentity,
        after: Option<HistoryCursor>,
        history: bool,
        files: bool,
        version: AccountSyncVersion,
    ) -> Result<AccountExportPage, NodeError> {
        self.prepare_account_page(requester, after, history, files, version, None)
    }

    pub(super) fn prepare_account_page(
        &self,
        requester: &PublicIdentity,
        after: Option<HistoryCursor>,
        history: bool,
        files: bool,
        version: AccountSyncVersion,
        comparison: Option<(&[AccountPreference], [u8; 32])>,
    ) -> Result<AccountExportPage, NodeError> {
        if !self.account_private_sibling_current(requester) {
            return Err(NodeError::Authorization(
                "account archive requester binding changed".into(),
            ));
        }
        let mut cache = self
            .account_archive_cache
            .lock()
            .expect("archive cache mutex");
        if !cache.initialized {
            self.initialize_archive()?;
            cache.initialized = true;
        }
        let key = self.archive_key(requester, history, files, version)?;
        let token = key.token()?;
        let previous = self.storage.database().read(|c| {
            Ok(c.query_row(
                "SELECT token,ready,deadline FROM account_archive_state WHERE singleton=1",
                [],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, Option<Vec<u8>>>(2)?,
                    ))
                },
            )
            .optional()?)
        })?;
        let fresh = previous.as_ref().is_some_and(|(old, ready, deadline)| {
            *ready
                && old == &token
                && deadline
                    .as_ref()
                    .is_none_or(|d| d.as_slice() > self.expiry_now().to_be_bytes().as_slice())
        });
        if !fresh {
            let incremental = previous.as_ref().is_some_and(|(old, ready, deadline)| {
                *ready
                    && deadline
                        .as_ref()
                        .is_none_or(|d| d.as_slice() > self.expiry_now().to_be_bytes().as_slice())
                    && bincode::deserialize::<ArchiveKey>(old)
                        .is_ok_and(|old| old.accepts_append_only_change(&key))
            });
            if !incremental {
                self.reset_archive(&token)?;
            } else {
                self.storage.database().transaction(|c| {
                    c.execute(
                        "UPDATE account_archive_state SET token=?1,ready=0 WHERE singleton=1",
                        [token.as_slice()],
                    )?;
                    Ok(())
                })?;
            }
            self.build_archive_index(&key, &mut cache)?;
            if !key
                .accepts_append_only_change(&self.archive_key(requester, history, files, version)?)
            {
                return Err(NodeError::Channel(
                    "account archive changed while indexing".into(),
                ));
            }
            self.storage.database().transaction(|c| {
                c.execute(
                    "UPDATE account_archive_state SET ready=1 WHERE singleton=1",
                    [],
                )?;
                Ok(())
            })?;
            #[cfg(test)]
            {
                cache.builds += 1;
            }
        }
        let archive_digest = self.storage.database().read(|c| {
            let (xor, count): (Vec<u8>, i64) = c.query_row(
                "SELECT digest_xor,records FROM account_archive_state WHERE singleton=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok(digest(
                xor.try_into()
                    .map_err(|_| LogError::CorruptFile("invalid archive digest".into()))?,
                u64::try_from(count)
                    .map_err(|_| LogError::CorruptFile("invalid archive count".into()))?,
            ))
        })?;
        // Only a completed sweep supplies a comparable first-page digest.
        // Preserve the wire digest (including preferences) and never turn a
        // matching continuation into an acknowledgement of unseen rows.
        let archive_digest = if let Some((preferences, known)) = comparison {
            let combined = account_history_digest(archive_digest, preferences);
            if after.is_none() && known == combined {
                if !key.accepts_append_only_change(
                    &self.archive_key(requester, history, files, version)?,
                ) {
                    return Err(NodeError::Channel(
                        "account archive changed while comparing digest".into(),
                    ));
                }
                return Ok((Vec::new(), None, combined, key.controls));
            }
            combined
        } else {
            archive_digest
        };
        #[cfg(test)]
        {
            cache.page_selections += 1;
        }
        let (selected,more)=self.storage.database().read(|c|{
            let mut statement=c.prepare("SELECT tag,id,kind,ordinal,conversation,peer,charge FROM account_archive_rows WHERE (tag,id)>(?1,?2) ORDER BY tag,id LIMIT ?3")?;
            let mut rows=statement.query(params![after.map_or(-1_i64, |key| i64::from(key.tag)), after.as_ref().map_or(&[][..], |key| key.id.as_slice()),RECORDS_PER_PAGE as i64+1])?;let mut selected=Vec::new();let mut bytes=0usize;let mut more=false;
            while let Some(r)=rows.next()?{let charge=usize::try_from(r.get::<_,i64>(6)?).map_err(|_|LogError::InvalidPageBudget)?;if selected.len()==RECORDS_PER_PAGE||bytes.checked_add(charge).is_none_or(|n|n>8*1024*1024){if selected.is_empty(){return Err(LogError::PageBudgetTooSmall{required:charge});}more=true;break;}bytes+=charge;let id:Vec<u8>=r.get(1)?;let conv:Vec<u8>=r.get(4)?;selected.push(ArchiveRow{key:HistoryCursor{tag:r.get(0)?,id:id.try_into().map_err(|_|LogError::CorruptFile("invalid archive id".into()))?},kind:r.get(2)?,ordinal:r.get(3)?,conversation:ConversationId::new(conv.try_into().map_err(|_|LogError::CorruptFile("invalid archive host".into()))?),peer:r.get(5)?,charge});}
            #[cfg(test)]
            {
                drop(rows);
                cache.page_fullscan_steps = statement.get_status(rusqlite::StatementStatus::FullscanStep);
            }
            Ok((selected,more))
        })?;
        let next = more.then(|| selected.last().expect("nonempty bounded archive page").key);
        let read_sources = {
            let _log = self.log.lock().expect("log mutex");
            let mut conversations = HashSet::new();
            selected
                .iter()
                .filter(|row| conversations.insert(row.conversation))
                .map(|row| {
                    self.capture_history_read_source(row.conversation)
                        .map(|source| (row.conversation, source))
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        #[cfg(test)]
        {
            cache.page_source_checks = read_sources.len();
        }
        let mut records = Vec::new();
        for row in selected.iter().take(RECORDS_PER_PAGE) {
            if let Some(record) = self.materialize_archive_row(row)? {
                records.push(record);
            }
        }
        if !key.accepts_append_only_change(&self.archive_key(requester, history, files, version)?) {
            return Err(NodeError::Channel(
                "account archive changed while selecting page".into(),
            ));
        }
        for (conversation, source) in read_sources {
            self.check_history_read_source(conversation, source.as_ref())?;
        }
        Ok((records, next, archive_digest, key.controls))
    }
    fn materialize_archive_row(
        &self,
        row: &ArchiveRow,
    ) -> Result<Option<HistoryRecord>, NodeError> {
        let source = {
            let _log = self.log.lock().expect("log mutex");
            self.capture_history_read_source(row.conversation)?
        };
        let record = self.materialize_ready_archive_row(row)?;
        self.check_history_read_source(row.conversation, source.as_ref())?;
        Ok(record)
    }
    fn materialize_ready_archive_row(
        &self,
        row: &ArchiveRow,
    ) -> Result<Option<HistoryRecord>, NodeError> {
        let stale = || NodeError::Channel("account archive selector invalidated".into());
        let target = EventId::new(row.key.id);
        if self
            .account_suppression
            .lock()
            .expect("suppression mutex")
            .contains(row.conversation, target)?
        {
            return Ok(None);
        }
        if row.kind == FILES {
            let file_book = self.files.lock().expect("file book mutex").clone();
            if !file_book.eligible_ordinal(row.ordinal)? {
                return Ok(None);
            }
            let entry = self
                .received_files
                .lock()
                .expect("files mutex")
                .row_by_ordinal(row.ordinal)?
                .ok_or_else(stale)?;
            if entry.conversation != row.conversation || entry.event_id != target {
                return Err(stale());
            }
            {
                let delivery = self.delivery.lock().expect("delivery mutex");
                if delivery.file_erased(entry.conversation, entry.event_id)
                    || delivery.manifest_event_erased(entry.event_id)
                {
                    return Ok(None);
                }
            }
            if self.file_message_row_suppressed(&entry)?
                || self.recipient_expired(&entry.plaintext, entry.event_id, entry.wall_clock)
            {
                return Ok(None);
            }
            let selected = self.log.lock().expect("log mutex").get(&entry.event_id)?;
            let proof = match selected {
                Some(event) => Some(event),
                None => self
                    .account_file_proofs
                    .lock()
                    .expect("proofs mutex")
                    .get(&entry.event_id)?,
            };
            let Some(proof) = proof.as_ref() else {
                return Ok(None);
            };
            if super::super::files::eligible_manifest_row(&entry, Some(proof), None).is_none() {
                return Ok(None);
            }
            let author = self.file_message_row_author_account(&entry, Some(proof))?;
            if self.message_recalled_selected(
                entry.conversation,
                entry.event_id,
                row.peer.as_deref(),
                author.as_deref(),
            )? {
                return Ok(None);
            }
            let payload = bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .serialize(&FileCardPayloadRef {
                    manifest: &entry.plaintext,
                    proof,
                })
                .map_err(|_| stale())?;
            if payload.len() > MAX_RECORD {
                return Ok(None);
            }
            return Ok(Some(HistoryRecord::FileCard(FileCardRecord {
                host: *entry.conversation.as_bytes(),
                peer_account: row.peer.clone(),
                from: entry.from,
                wall_clock: entry.wall_clock,
                event_id: row.key.id,
                payload,
            })));
        }
        let (conversation, from, wall_clock, plaintext) = if row.kind == SENT {
            let entry = self
                .sentlog
                .lock()
                .expect("sent mutex")
                .row_by_ordinal(row.ordinal)?
                .ok_or_else(stale)?;
            (
                entry.conversation,
                self.user_id(),
                entry.wall_clock,
                entry.plaintext,
            )
        } else {
            let entry = self
                .received
                .lock()
                .expect("received mutex")
                .row_by_ordinal(row.ordinal)?
                .ok_or_else(stale)?;
            if row.key.tag == 1 && entry.event_id != target {
                return Err(stale());
            }
            (
                entry.conversation,
                entry.from,
                entry.wall_clock,
                entry.plaintext,
            )
        };
        if conversation != row.conversation || plaintext.is_empty() || plaintext.len() > MAX_RECORD
        {
            return Ok(None);
        }
        if row.key.tag == 1 {
            if self.recipient_expired(&plaintext, target, wall_clock)
                || self.message_recalled_selected(conversation, target, None, None)?
            {
                return Ok(None);
            }
            return Ok(Some(HistoryRecord::Channel(ChannelRecord {
                conversation: *conversation.as_bytes(),
                from,
                wall_clock,
                plaintext,
                event_id: row.key.id,
            })));
        }
        let Some(env) = DmEnvelope::decode_ref(&plaintext) else {
            return Ok(None);
        };
        let own = self.account_id();
        let peer = if env.route.sender_account == own {
            env.route.recipient_account
        } else if env.route.recipient_account == own {
            env.route.sender_account
        } else {
            return Ok(None);
        };
        if env.msg_id != row.key.id
            || account_conversation_id(&own, peer) != conversation
            || (row.kind == SENT && env.route.sender_account != own)
            || (row.kind == RECEIVED && env.route.sender_account != from)
            || self.recipient_expired(env.body, target, wall_clock)
        {
            return Ok(None);
        }
        if self.message_recalled_selected(
            conversation,
            target,
            Some(peer),
            Some(env.route.sender_account),
        )? {
            return Ok(None);
        }
        Ok(Some(HistoryRecord::Direct(BackfillRecord {
            conv: *conversation.as_bytes(),
            from: env.route.sender_account.to_owned(),
            wall_clock,
            plaintext,
            event_id: row.key.id,
        })))
    }
}

#[cfg(test)]
mod lock_order_tests {
    use super::*;

    #[test]
    fn archive_snapshot_does_not_hold_sidecars_while_waiting_for_policy() {
        let (_directory, source, sibling) = super::super::selection_tests::sibling_nodes();
        let (arrived, waiting) = std::sync::mpsc::sync_channel(1);
        *source.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
            if phase == "archive_policy_snapshot_begin" {
                let _ = arrived.try_send(());
            }
        }));
        // Attachment commit owns policy before inspecting file sidecars. Hold
        // exactly that guard, then probe the archive's genuine policy boundary
        // without ever waiting for another mutex while policy remains held.
        let policy = source.account_sync_policy.lock().unwrap();
        let expected_revision = policy.revision();
        let worker_source = source.clone();
        let requester = sibling.identity.public();
        let worker = std::thread::spawn(move || {
            worker_source.archive_key(&requester, true, true, AccountSyncVersion::V2)
        });
        let reached_policy = waiting.recv_timeout(std::time::Duration::from_secs(5));
        let sent_available = source.sentlog.try_lock().is_ok();
        let received_available = source.received.try_lock().is_ok();
        let files_available = source.received_files.try_lock().is_ok();
        drop(policy);
        let snapshot = worker.join();
        *source.account_client_test_hook.lock().unwrap() = None;
        assert!(
            reached_policy.is_ok(),
            "archive reached its real policy boundary"
        );
        assert!(
            sent_available && received_available && files_available,
            "archive must wait for policy without retaining sent, received or file sidecars: sent={sent_available} received={received_available} files={files_available}"
        );
        let snapshot = snapshot
            .expect("archive worker joins after policy release")
            .expect("archive snapshot completes after policy release");
        assert_eq!(snapshot.revisions[3], expected_revision);
        source
            .set_device_sync_category(crate::node::SyncCategory::History, false)
            .unwrap();
        let changed = source
            .archive_key(
                &sibling.identity.public(),
                true,
                true,
                AccountSyncVersion::V2,
            )
            .unwrap();
        assert!(
            !snapshot.accepts_append_only_change(&changed),
            "an earlier policy snapshot cannot accept a later policy revision"
        );
    }

    #[test]
    fn archive_snapshot_does_not_hold_sidecars_while_waiting_for_file_proofs() {
        let (_directory, source, sibling) = super::super::selection_tests::sibling_nodes();
        let (arrived, waiting) = std::sync::mpsc::sync_channel(1);
        *source.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
            if phase == "archive_file_proofs_snapshot_begin" {
                let _ = arrived.try_send(());
            }
        }));
        // Logical-file identity import owns proofs before examining file rows.
        // Hold its exact mutex, then probe all sidecars without waiting for them.
        let proofs = source.account_file_proofs.lock().unwrap();
        let expected_revision = proofs.revision().unwrap();
        let worker_source = source.clone();
        let requester = sibling.identity.public();
        let worker = std::thread::spawn(move || {
            worker_source.archive_key(&requester, true, true, AccountSyncVersion::V2)
        });
        let reached_proofs = waiting.recv_timeout(std::time::Duration::from_secs(5));
        let sent_available = source.sentlog.try_lock().is_ok();
        let received_available = source.received.try_lock().is_ok();
        let files_available = source.received_files.try_lock().is_ok();
        drop(proofs);
        let snapshot = worker.join();
        *source.account_client_test_hook.lock().unwrap() = None;
        assert!(
            reached_proofs.is_ok(),
            "archive reached its real file-proof boundary"
        );
        assert!(
            sent_available && received_available && files_available,
            "archive must wait for file proofs without retaining sent, received or file sidecars: sent={sent_available} received={received_available} files={files_available}"
        );
        let snapshot = snapshot
            .expect("archive worker joins after proof guard release")
            .expect("archive snapshot completes after proof guard release");
        assert_eq!(snapshot.revisions[10], expected_revision);
        let proof = Event::new(
            &source.identity,
            ConversationId::new([51; 32]),
            1,
            vec![],
            1,
            1,
            crate::eventlog::EventKind::FileManifest,
            vec![1],
        );
        source
            .account_file_proofs
            .lock()
            .unwrap()
            .insert(proof)
            .unwrap();
        let changed = source
            .archive_key(
                &sibling.identity.public(),
                true,
                true,
                AccountSyncVersion::V2,
            )
            .unwrap();
        assert!(
            !snapshot.accepts_append_only_change(&changed),
            "an earlier file-proof snapshot cannot accept a later proof revision"
        );
    }

    #[test]
    fn archive_snapshot_does_not_hold_suppression_while_waiting_for_file_identities() {
        let (_directory, source, sibling) = super::super::selection_tests::sibling_nodes();
        let (arrived, waiting) = std::sync::mpsc::sync_channel(1);
        *source.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
            if phase == "archive_file_identities_snapshot_begin" {
                let _ = arrived.try_send(());
            }
        }));
        // File visibility owns identity before suppression. A revision array
        // must not silently retain suppression's temporary guard across identity.
        let identities = source.file_message_identities.lock().unwrap();
        let expected_revision = identities.revision().unwrap();
        let worker_source = source.clone();
        let requester = sibling.identity.public();
        let worker = std::thread::spawn(move || {
            worker_source.archive_key(&requester, true, true, AccountSyncVersion::V2)
        });
        let reached_identities = waiting.recv_timeout(std::time::Duration::from_secs(5));
        let suppression_available = source.account_suppression.try_lock().is_ok();
        drop(identities);
        let snapshot = worker.join();
        *source.account_client_test_hook.lock().unwrap() = None;
        assert!(
            reached_identities.is_ok(),
            "archive reached its real identity boundary"
        );
        assert!(
            suppression_available,
            "archive must release its suppression snapshot before waiting for identity"
        );
        let snapshot = snapshot
            .expect("archive worker joins after identity guard release")
            .expect("archive snapshot completes after identity guard release");
        assert_eq!(snapshot.revisions[9], expected_revision);
        source
            .account_suppression
            .lock()
            .unwrap()
            .suppress(ConversationId::new([52; 32]), EventId::new([53; 32]))
            .unwrap();
        let changed = source
            .archive_key(
                &sibling.identity.public(),
                true,
                true,
                AccountSyncVersion::V2,
            )
            .unwrap();
        assert!(
            !snapshot.accepts_append_only_change(&changed),
            "an earlier suppression snapshot cannot accept a later local erasure"
        );
    }
}
