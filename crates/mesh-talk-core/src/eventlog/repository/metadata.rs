use super::*;
use mesh_replication::InventoryDigest;

/// One checked index result for this leased repository and domain. This
/// records only the presence of a kind, never the caller's authorization.
pub(super) struct KindProbe {
    source: CommittedSource,
    conversation: ConversationId,
    kind: EventKind,
    pub(super) present: bool,
}

pub(super) const HAS_KIND_SQL: &str = "SELECT EXISTS(SELECT 1 FROM retained_events
    INDEXED BY retained_events_kind_author WHERE domain=?1 AND conversation=?2 AND kind=?3)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ConversationMetadata {
    pub conversation: ConversationId,
    pub revision: i64,
    pub count: u64,
    pub stored_bytes: u64,
    pub estimated_bytes: u64,
    pub max_lamport: u64,
    pub channel_v2: bool,
    pub channel_v3: bool,
    pub channel_v4: bool,
}
pub(super) const METADATA_COLUMNS: &str = "conversation,revision,event_count,stored_bytes,max_lamport,v2_count,v3_count,v4_count,estimated_bytes";
pub(super) fn read_metadata(row: &Row<'_>) -> Result<ConversationMetadata, LogError> {
    let count = nonnegative(row.get(2)?)?;
    let v2 = nonnegative(row.get(5)?)?;
    let v3 = nonnegative(row.get(6)?)?;
    let v4 = nonnegative(row.get(7)?)?;
    if v2 > count || v3 > count || v4 > count {
        return Err(corrupt("capability count exceeds event count"));
    }
    Ok(ConversationMetadata {
        conversation: ConversationId::new(blob(row, 0)?),
        revision: nonnegative(row.get(1)?)?,
        count: count as u64,
        stored_bytes: nonnegative(row.get(3)?)? as u64,
        estimated_bytes: nonnegative(row.get(8)?)? as u64,
        max_lamport: u64::from_be_bytes(blob(row, 4)?),
        channel_v2: v2 != 0,
        channel_v3: v3 != 0,
        channel_v4: v4 != 0,
    })
}
/// Physical retained-row charge. Logical hiding must preserve these counters
/// until row reclamation; serialized storage bytes have a different meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DomainChargeMetadata {
    pub event_count: u64,
    pub estimated_bytes: u64,
}
const PROFILE_PUBLICATIONS: &str = "CREATE TABLE profile_publication_hints(sequence INTEGER PRIMARY KEY AUTOINCREMENT,domain BLOB NOT NULL CHECK(typeof(domain)='blob' AND length(domain)=16),publication BLOB NOT NULL CHECK(typeof(publication)='blob' AND length(publication)=32),event_id BLOB NOT NULL CHECK(typeof(event_id)='blob' AND length(event_id)=32),UNIQUE(domain,publication));";
const MAX_PROFILE_PUBLICATIONS: i64 = 1024;
fn publication_table_present(c: &Connection) -> Result<bool, LogError> {
    // A trigger can share a table's name. Prefer the table, but reject a
    // same-named object if the expected table itself is missing.
    let mut statement = c.prepare_cached(
        "SELECT type,sql FROM main.sqlite_master WHERE name='profile_publication_hints'
         ORDER BY (type='table') DESC LIMIT 1",
    )?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Ok(false);
    };
    if row.get::<_, String>(0)? != "table"
        || row.get::<_, String>(1)?.trim() != PROFILE_PUBLICATIONS.trim_end_matches(';')
    {
        return Err(corrupt("incompatible profile publication schema"));
    }
    Ok(true)
}

// The connection owner must never accept an arbitrary SQL closure as a
// profile append. Only this module can construct the checked operation.
pub(crate) struct ProfilePublication<'a> {
    repository: &'a EventRepository,
    event: &'a Event,
    key: &'a [u8; 32],
}
impl ProfilePublication<'_> {
    pub(crate) fn apply(self, c: &Connection) -> Result<AppendOutcome, LogError> {
        let Self {
            repository,
            event,
            key,
        } = self;
        let outcome = repository.append_on(c, event)?;
        if !publication_table_present(c)? {
            c.execute_batch(PROFILE_PUBLICATIONS)?;
        }
        c.execute("INSERT INTO profile_publication_hints(domain,publication,event_id) VALUES(?1,?2,?3) ON CONFLICT(domain,publication) DO UPDATE SET event_id=excluded.event_id", params![repository.domain.0.as_slice(), key.as_slice(), event.id.as_bytes().as_slice()])?;
        c.execute("DELETE FROM profile_publication_hints WHERE sequence IN (SELECT sequence FROM profile_publication_hints ORDER BY sequence DESC LIMIT -1 OFFSET ?1)", [MAX_PROFILE_PUBLICATIONS])?;
        Ok(outcome)
    }
}

impl EventRepository {
    /// Exact retained kind cardinality, without fetching encrypted event bodies.
    pub(crate) fn count_kind(
        &self,
        conv: &ConversationId,
        kind: EventKind,
    ) -> Result<u64, LogError> {
        self.database.read(|c| {
            self.require_active_on(c, conv)?;
            if kind == EventKind::Message && !self.has_non_message_on(c, conv)? {
                return Ok(self.metadata_on(c, conv)?.map_or(0, |metadata| metadata.count));
            }
            let count: i64 = c.prepare_cached("SELECT count(*) FROM retained_events INDEXED BY retained_events_kind_author WHERE domain=?1 AND conversation=?2 AND kind=?3")?.query_row(params![self.domain.0.as_slice(),conv.as_bytes().as_slice(),kind as i64],|r|r.get(0))?;
            Ok(nonnegative(count)? as u64)
        })
    }

    /// Chunk-only streams can be large. Probe the first indexed kind above
    /// Message (the lowest wire tag) without counting or loading their events.
    pub(crate) fn has_non_message_event(&self, conv: &ConversationId) -> Result<bool, LogError> {
        self.database.read(|c| {
            self.require_active_on(c, conv)?;
            self.has_non_message_on(c, conv)
        })
    }

    fn has_non_message_on(&self, c: &Connection, conv: &ConversationId) -> Result<bool, LogError> {
        Ok(c.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM retained_events INDEXED BY retained_events_kind_author
                 WHERE domain=?1 AND conversation=?2 AND kind>?3)",
        )?
        .query_row(
            params![
                self.domain.0.as_slice(),
                conv.as_bytes().as_slice(),
                EventKind::Message as i64
            ],
            |row| row.get(0),
        )?)
    }

    /// A covering kind index answers capability admission without event bodies.
    pub(crate) fn has_kind(
        &self,
        conv: &ConversationId,
        kind: EventKind,
    ) -> Result<bool, LogError> {
        self.database.read(|c| self.has_kind_on(c, conv, kind))
    }

    /// Callers sharing a guard must check the repository's connection identity.
    /// A batch of direct offers often asks about the same membership twice
    /// per file. Keep the active-scope check and kind lookup together.
    pub(crate) fn has_kind_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
        kind: EventKind,
    ) -> Result<bool, LogError> {
        let source = self.committed_source_on(c)?;
        if let Some(current) = source
            && let Ok(last) = self.last_kind_probe.try_lock()
            && let Some(hit) = last.as_ref()
            && hit.source == current
            && hit.conversation == *conv
            && hit.kind == kind
        {
            return Ok(hit.present);
        }
        self.require_active_on(c, conv)?;
        let present = c.prepare_cached(HAS_KIND_SQL)?.query_row(
            params![
                self.domain.0.as_slice(),
                conv.as_bytes().as_slice(),
                kind as i64
            ],
            |r| r.get(0),
        )?;
        if let Some(source) = source
            && let Ok(mut last) = self.last_kind_probe.try_lock()
        {
            *last = Some(KindProbe {
                source,
                conversation: *conv,
                kind,
                present,
            });
        }
        Ok(present)
    }

    pub(crate) fn domain_charge_on(
        &self,
        c: &Connection,
    ) -> Result<DomainChargeMetadata, LogError> {
        let (count, bytes): (i64, i64) = c
            .prepare_cached(
                "SELECT event_count,estimated_bytes FROM event_domains WHERE domain=?1",
            )?
            .query_row([self.domain.0.as_slice()], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(DomainChargeMetadata {
            event_count: nonnegative(count)? as u64,
            estimated_bytes: nonnegative(bytes)? as u64,
        })
    }

    pub(crate) fn metadata_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
    ) -> Result<Option<ConversationMetadata>, LogError> {
        self.require_active_on(c, conv)?;
        let mut stmt = c.prepare_cached(&format!(
            "SELECT {METADATA_COLUMNS} FROM event_conversations WHERE domain=?1 AND conversation=?2"
        ))?;
        let mut rows = stmt.query(params![
            self.domain.0.as_slice(),
            conv.as_bytes().as_slice()
        ])?;
        rows.next()?.map(read_metadata).transpose()
    }
    pub(crate) fn metadata(
        &self,
        conv: &ConversationId,
    ) -> Result<Option<ConversationMetadata>, LogError> {
        self.database.read(|c| self.metadata_on(c, conv))
    }
    pub(crate) fn count(&self, conv: &ConversationId) -> Result<u64, LogError> {
        Ok(self.metadata(conv)?.map_or(0, |m| m.count))
    }
    /// Tail in the same (Lamport clock, event ID) order as events_page.
    pub(crate) fn count_and_last_id(
        &self,
        conv: &ConversationId,
    ) -> Result<(u64, Option<EventId>), LogError> {
        self.database.read(|c| {
            let count = self.metadata_on(c, conv)?.map_or(0, |meta| meta.count);
            let mut stmt = c.prepare_cached(
                "SELECT id FROM retained_events WHERE domain=?1 AND conversation=?2
                 ORDER BY lamport DESC,id DESC LIMIT 1",
            )?;
            let mut rows = stmt.query(params![
                self.domain.0.as_slice(),
                conv.as_bytes().as_slice()
            ])?;
            let last = rows
                .next()?
                .map(|row| blob(row, 0).map(EventId::new))
                .transpose()?;
            if (count == 0) != last.is_none() {
                return Err(corrupt("event count disagrees with retained tail"));
            }
            Ok((count, last))
        })
    }
    /// Persist only a locally verified fresh linear chain. The foreign key
    /// retires the witness with the signed terminal event, including pruning.
    pub(crate) fn remember_original_file_head(
        &self,
        file: ConversationId,
        author: Author,
        count: u64,
        head: EventId,
    ) -> Result<(), LogError> {
        let sql_count = i64::try_from(count).map_err(|_| LogError::RepositoryCounterExhausted)?;
        self.database.transaction(|c| {
            c.execute_batch(
                "CREATE TABLE IF NOT EXISTS participant_original_file_heads(
                    domain BLOB NOT NULL, id BLOB NOT NULL, PRIMARY KEY(domain,id),
                    FOREIGN KEY(domain,id) REFERENCES retained_events(domain,id) ON DELETE CASCADE
                ) WITHOUT ROWID",
            )?;
            c.execute(
                "INSERT OR IGNORE INTO participant_original_file_heads
                 SELECT e.domain,e.id FROM retained_events e JOIN event_conversations s
                   ON s.domain=e.domain AND s.conversation=e.conversation
                 WHERE e.domain=?1 AND e.id=?2 AND e.conversation=?3 AND e.author=?4
                   AND e.seq=?5 AND e.kind=?6 AND s.lifecycle=0 AND s.destructive_epoch=0
                   AND s.event_count=?7 AND s.revision=s.event_count",
                params![
                    self.domain.0.as_slice(),
                    head.as_bytes().as_slice(),
                    file.as_bytes().as_slice(),
                    author.ed25519_pub().as_slice(),
                    count.to_be_bytes().as_slice(),
                    EventKind::Message as i64,
                    sql_count
                ],
            )?;
            Ok(())
        })
    }

    pub(crate) fn original_file_head_known(&self, head: EventId) -> Result<bool, LogError> {
        self.database.read(|c| {
            let installed: bool=c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='participant_original_file_heads')",
                [],|r|r.get(0),
            )?;
            if !installed {return Ok(false)}
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM participant_original_file_heads WHERE domain=?1 AND id=?2)",
                params![self.domain.0.as_slice(),head.as_bytes().as_slice()],|r|r.get(0),
            )?)
        })
    }
    #[cfg(test)]
    pub(crate) fn network_header_reads(&self) -> usize {
        self.network_header_fetches
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    /// Optional sender provenance only. Missing/retired originals never qualify.
    pub(crate) fn profile_publication_id(
        &self,
        key: &[u8; 32],
    ) -> Result<Option<EventId>, LogError> {
        self.database.read(|c| {
            if !publication_table_present(c)? {
                return Ok(None);
            }
            let id: Option<Vec<u8>> = c.query_row(
                "SELECT event_id FROM profile_publication_hints WHERE domain=?1 AND publication=?2",
                params![self.domain.0.as_slice(), key.as_slice()], |r| r.get(0)).optional()?;
            id.map(|id| {
                id.try_into()
                    .map(EventId::new)
                    .map_err(|_| corrupt("invalid profile publication reference"))
            })
            .transpose()
        })
    }
    /// The fingerprint is local sender provenance. Commit it with its canonical
    /// event, so a failed append cannot leave evidence of a successful publication.
    pub(crate) fn append_profile_publication(
        &self,
        event: &Event,
        key: &[u8; 32],
    ) -> Result<AppendOutcome, LogError> {
        if event.kind != EventKind::Profile {
            return Err(corrupt("profile publication requires a Profile event"));
        }
        self.database.profile_publication(ProfilePublication {
            repository: self,
            event,
            key,
        })
    }

    pub(crate) fn authored_header(
        &self,
        conv: &ConversationId,
        author: Author,
        seq: u64,
    ) -> Result<Option<EventHeader>, LogError> {
        self.database.read(|c|{
            self.require_active_on(c,conv)?;
            let mut statement=c.prepare(&format!("SELECT {HEADER_COLUMNS} FROM retained_events WHERE domain=?1 AND conversation=?2 AND author=?3 AND seq=?4"))?;
            let mut rows=statement.query(params![self.domain.0.as_slice(),conv.as_bytes().as_slice(),author.ed25519_pub().as_slice(),seq.to_be_bytes().as_slice()])?;
            rows.next()?.map(read_header).transpose()
        })
    }
    /// Look up one signed file chunk using the manifest's exact file scope and
    /// author. This is a storage selection only; callers must qualify export
    /// authority for the authenticated peer before serving it.
    pub(crate) fn authored_file_chunk(
        &self,
        file: &ConversationId,
        author: Author,
        index: u32,
        allocation_budget: usize,
    ) -> Result<Option<Event>, LogError> {
        let sequence = u64::from(index) + 1;
        let Some(header) = self.authored_header(file, author, sequence)? else {
            return Ok(None);
        };
        if header.kind != EventKind::Message {
            return Ok(None);
        }
        Ok(self
            .get_bounded(&header.id, allocation_budget)?
            .filter(|event| {
                event.conversation_id == *file
                    && event.author == author
                    && event.seq == sequence
                    && event.kind == EventKind::Message
            }))
    }

    pub(crate) fn author_max(
        &self,
        conv: &ConversationId,
        author: &Author,
    ) -> Result<Option<u64>, LogError> {
        self.database.read(|c| {
            self.require_active_on(c, conv)?;
            let mut stmt=c.prepare("SELECT max_seq FROM event_author_max WHERE domain=?1 AND conversation=?2 AND author=?3")?;
            let mut rows=stmt.query(params![self.domain.0.as_slice(),conv.as_bytes().as_slice(),author.ed25519_pub().as_slice()])?;
            rows.next()?.map(|row|Ok(u64::from_be_bytes(blob(row,0)?))).transpose()
        })
    }
    pub(crate) fn next_sequence(
        &self,
        conv: &ConversationId,
        author: &Author,
    ) -> Result<u64, LogError> {
        self.author_max(conv, author)?
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(LogError::SequenceExhausted)
    }
    pub(crate) fn authored_event(
        &self,
        conv: &ConversationId,
        author: &Author,
        seq: u64,
    ) -> Result<Option<Event>, LogError> {
        self.database.read(|c| {
            self.require_active_on(c, conv)?;
            let mut stmt=c.prepare("SELECT id FROM retained_events WHERE domain=?1 AND conversation=?2 AND author=?3 AND seq=?4")?;
            let mut rows=stmt.query(params![self.domain.0.as_slice(),conv.as_bytes().as_slice(),author.ed25519_pub().as_slice(),seq.to_be_bytes().as_slice()])?;
            let id=rows.next()?.map(|row|blob(row,0).map(EventId::new)).transpose()?;
            id.map(|id|self.get_on(c,&id)?.ok_or_else(||corrupt("authored event disappeared"))).transpose()
        })
    }
    /// Collecting compatibility operation: memory is proportional to frontier
    /// cardinality. Bounded consumers use heads_page instead.
    pub(crate) fn heads(&self, conv: &ConversationId) -> Result<Vec<EventId>, LogError> {
        self.database.read(|c| self.heads_on(c, conv))
    }
    fn heads_on(&self, c: &Connection, conv: &ConversationId) -> Result<Vec<EventId>, LogError> {
        self.require_active_on(c, conv)?;
        let mut stmt = c.prepare(
            "SELECT id FROM event_heads WHERE domain=?1 AND conversation=?2 ORDER BY id",
        )?;
        let mut rows = stmt.query(params![
            self.domain.0.as_slice(),
            conv.as_bytes().as_slice()
        ])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            ids.push(EventId::new(blob(row, 0)?));
        }
        Ok(ids)
    }
    /// Complete signed parents inherently allocate the complete current frontier.
    /// A caller preparing a local event must account for that single-event cost.
    pub(crate) fn prepare(&self, conv: &ConversationId) -> Result<(Vec<EventId>, u64), LogError> {
        self.database.read(|c| {
            let next = self
                .metadata_on(c, conv)?
                .map_or(0, |m| m.max_lamport)
                .checked_add(1)
                .ok_or(LogError::ClockExhausted)?;
            Ok((self.heads_on(c, conv)?, next))
        })
    }
    /// SHA256(countLE || IDs sorted by ID), unchanged from the wire owner.
    /// First call after mutation scans O(N) indexed IDs; unchanged reopen uses
    /// the persisted revision cache. Neither path reads any event body.
    pub(crate) fn fingerprint_and_len(
        &self,
        conv: &ConversationId,
    ) -> Result<([u8; 32], u64), LogError> {
        self.database.transaction(|tx| {
            let Some(metadata)=self.metadata_on(tx,conv)? else {
                return Ok((InventoryDigest::new(0).finish(),0));
            };
            let (cached_revision,cached):(Option<i64>,Option<Vec<u8>>)=tx.query_row("SELECT fingerprint_revision,fingerprint FROM event_conversations WHERE domain=?1 AND conversation=?2",params![self.domain.0.as_slice(),conv.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;
            match (cached_revision,cached) {
                (Some(revision),Some(digest)) => {
                    nonnegative(revision)?;
                    let digest:[u8;32]=digest.try_into().map_err(|_|corrupt("invalid persisted fingerprint"))?;
                    if revision>metadata.revision {return Err(corrupt("fingerprint revision exceeds conversation"));}
                    if revision==metadata.revision {return Ok((digest,metadata.count));}
                }
                (None,None)=>{},
                _=>return Err(corrupt("incomplete persisted fingerprint")),
            }
            let mut hasher=InventoryDigest::new(metadata.count);
            let mut stmt=tx.prepare("SELECT id FROM retained_events WHERE domain=?1 AND conversation=?2 ORDER BY id")?;
            let mut rows=stmt.query(params![self.domain.0.as_slice(),conv.as_bytes().as_slice()])?;
            let mut count=0u64;
            while let Some(row)=rows.next()? {
                hasher.update(&blob::<32>(row,0)?);count=count.checked_add(1).ok_or(LogError::RepositoryCounterExhausted)?;
                #[cfg(test)] self.fingerprint_ids.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
            }
            if count!=metadata.count {return Err(corrupt("fingerprint event count disagrees"));}
            let digest:[u8;32]=hasher.finish();
            tx.execute("UPDATE event_conversations SET fingerprint_revision=?3,fingerprint=?4 WHERE domain=?1 AND conversation=?2",params![self.domain.0.as_slice(),conv.as_bytes().as_slice(),metadata.revision,digest.as_slice()])?;
            Ok((digest,count))
        })
    }
    /// One already caller-bounded batch for a new conversation. No all-history
    /// validator or shadow log: earlier inserts are visible inside this SQL tx.
    pub(crate) fn append_channel_batch_atomic(&self, events: &[Event]) -> Result<(), LogError> {
        self.append_channel_batch_observed(events, |_, _, _| Ok(()))
    }

    pub(crate) fn append_channel_batch_observed(
        &self,
        events: &[Event],
        mut observe: impl FnMut(&Connection, EventDomainId, &Event) -> Result<(), LogError>,
    ) -> Result<(), LogError> {
        let Some(first) = events.first() else {
            return Ok(());
        };
        self.database.transaction(|tx| {
            if self
                .metadata_on(tx, &first.conversation_id)?
                .is_some_and(|m| m.count > 0)
            {
                return Err(LogError::AdmissionRejected("channel already exists".into()));
            }
            for event in events {
                if event.conversation_id != first.conversation_id {
                    return Err(LogError::AdmissionRejected(
                        "channel batch spans conversations".into(),
                    ));
                }
                if self.append_on(tx, event)? == AppendOutcome::Appended {
                    observe(tx, self.domain, event)?;
                }
            }
            #[cfg(test)]
            if let Some(hook) = self.before_mutation.lock().unwrap().take() {
                hook();
            }
            Ok(())
        })
    }
}
