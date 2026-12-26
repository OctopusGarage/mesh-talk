//! Signed attachment bodies keep their ciphertext in a per-transfer append file.
//! The database commits an extent only after its bytes are durable. The next
//! writer can overwrite an uncommitted tail after a rollback or crash.
use super::*;
use crate::storage::profile::publication_files::sync_parent;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS attachment_payload_files(
 domain BLOB NOT NULL, conversation BLOB NOT NULL, name BLOB NOT NULL UNIQUE,
 end_offset INTEGER NOT NULL DEFAULT 0 CHECK(end_offset>=0),
 refs INTEGER NOT NULL DEFAULT 0 CHECK(refs>=0), PRIMARY KEY(domain,conversation)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS attachment_payload_empty ON attachment_payload_files(domain) WHERE refs=0;
CREATE TRIGGER IF NOT EXISTS attachment_payload_release AFTER DELETE ON retained_events
WHEN OLD.stored_bytes < OLD.encoded_bytes
BEGIN UPDATE attachment_payload_files SET refs=refs-1
 WHERE domain=OLD.domain AND conversation=OLD.conversation; END;";

#[derive(Default)]
pub(super) struct PayloadWriter {
    file: Option<File>,
}

pub(crate) const STAGING_BATCH: usize = 8;

impl EventRepository {
    fn payload_path(&self, name: [u8; 16]) -> PathBuf {
        self.database
            .storage_path()
            .with_file_name(format!(".attachment-{}.pack", hex::encode(name)))
    }

    pub(crate) fn append_file_chunk(&self, event: &Event) -> Result<AppendOutcome, LogError> {
        self.append_file_chunks(std::slice::from_ref(event))
    }

    pub(crate) fn append_file_chunks(&self, events: &[Event]) -> Result<AppendOutcome, LogError> {
        let first = events
            .first()
            .ok_or_else(|| corrupt("empty attachment batch"))?;
        if events.len() > STAGING_BATCH
            || events.iter().any(|e| {
                e.conversation_id != first.conversation_id
                    || e.kind != EventKind::Message
                    || e.ciphertext.len() <= 8
                    || e.ciphertext.len() > crate::file::CHUNK_SIZE + 1024
            })
        {
            return Err(corrupt("invalid attachment batch"));
        }
        if self.payload_schema.get().is_none() {
            self.database.transaction(|c| {
                c.execute_batch(SCHEMA)?;
                Ok(())
            })?;
            let _ = self.payload_schema.set(());
        }
        let domain = self.domain.0.as_slice();
        let conv = first.conversation_id.as_bytes().as_slice();
        loop {
            let result = self.database.transaction(|c| {
                let mut locate = c.prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM attachment_payload_files
                     WHERE domain=?1 AND conversation=?2)",
                )?;
                let known: bool = locate.query_row(params![domain, conv], |row| row.get(0))?;
                if !known {
                    // Commit the name before creating a file. A concurrent
                    // cleanup can retire this empty reservation; check it again
                    // under the same writer transaction that appends the bytes.
                    c.execute(
                        "INSERT INTO attachment_payload_files(domain,conversation,name)
                         VALUES(?1,?2,randomblob(16))",
                        params![domain, conv],
                    )?;
                    return Ok(None);
                }
                let mut writer = PayloadWriter::default();
                let mut appended = None;
                for event in events {
                    let result = self.append_stored_on(c, event, Some(&mut writer), |_| {
                        Ok(AppendGate::<std::convert::Infallible>::Accept)
                    })?;
                    match result {
                        GatedAppend::Accepted(outcome) => appended = Some(outcome),
                        GatedAppend::Blocked(never) => match never {},
                    }
                }
                if let Some(file) = writer.file {
                    file.sync_data()?;
                }
                Ok(appended)
            })?;
            if let Some(outcome) = result {
                return Ok(outcome);
            }
        }
    }

    fn payload_location(
        &self,
        c: &Connection,
        conv: ConversationId,
    ) -> Result<([u8; 16], u64), LogError> {
        let mut query=c.prepare_cached(
            "SELECT name,end_offset FROM attachment_payload_files WHERE domain=?1 AND conversation=?2"
        )?;
        let (name, end) = query.query_row(
            params![self.domain.0.as_slice(), conv.as_bytes().as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((name, nonnegative(end)? as u64))
    }

    pub(super) fn pack_body(
        &self,
        c: &Connection,
        event: &Event,
        writer: &mut PayloadWriter,
    ) -> Result<Vec<u8>, LogError> {
        let (name, offset) = self.payload_location(c, event.conversation_id)?;
        if writer.file.is_none() {
            let path = self.payload_path(name);
            let mut options = OpenOptions::new();
            options.read(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.custom_flags(0x0020_0000);
            }
            let mut file = if offset == 0 {
                match options.create_new(true).open(&path) {
                    Ok(f) => f,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        options.create_new(false).open(&path)?
                    }
                    Err(e) => return Err(e.into()),
                }
            } else {
                options.open(&path)?
            };
            check_file(&file)?;
            let actual = file.metadata()?.len();
            if actual < offset {
                return Err(corrupt("truncated attachment payload"));
            }
            if actual > offset {
                file.set_len(offset)?;
            }
            file.seek(SeekFrom::Start(offset))?;

            if offset == 0 {
                sync_parent(&path)?;
            }
            writer.file = Some(file);
        }
        writer
            .file
            .as_mut()
            .expect("opened attachment batch")
            .write_all(&event.ciphertext)?;
        c.execute("UPDATE attachment_payload_files SET end_offset=end_offset+?3,refs=refs+1 WHERE domain=?1 AND conversation=?2",params![self.domain.0.as_slice(),event.conversation_id.as_bytes().as_slice(),integer(event.ciphertext.len())?])?;
        // Serialize only the signed metadata and the file offset. The signature
        // remains over the original ciphertext, and is checked after reading it.
        let metadata = Event {
            id: event.id,
            conversation_id: event.conversation_id,
            author: event.author,
            seq: event.seq,
            parents: event.parents.clone(),
            lamport: event.lamport,
            wall_clock: event.wall_clock,
            kind: event.kind,
            ciphertext: offset.to_le_bytes().to_vec(),
            sig: event.sig.clone(),
        };
        bincode::serialize(&metadata).map_err(|e| LogError::Serialization(e.to_string()))
    }

    pub(super) fn read_payload(
        &self,
        c: &Connection,
        h: &EventHeader,
        event: &mut Event,
    ) -> Result<(), LogError> {
        let offset = u64::from_le_bytes(
            event
                .ciphertext
                .as_slice()
                .try_into()
                .map_err(|_| corrupt("invalid attachment extent"))?,
        );
        event.ciphertext.resize(h.ciphertext_bytes, 0);
        self.read_extent(c, h, offset, &mut event.ciphertext)
    }

    pub(in crate::eventlog::repository) fn read_extent(
        &self,
        c: &Connection,
        h: &EventHeader,
        offset: u64,
        output: &mut [u8],
    ) -> Result<(), LogError> {
        let (name, end) = self.payload_location(c, h.conversation)?;
        if offset
            .checked_add(h.ciphertext_bytes as u64)
            .is_none_or(|n| n > end)
        {
            return Err(corrupt("attachment extent exceeds committed file"));
        }
        let mut file =
            crate::storage::profile::publication_files::reader(&self.payload_path(name))?;
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(output)?;
        Ok(())
    }

    // Only exact Profile and consent classifications can cross an uninterrupted
    // run of attachment cleanups. Never use this for traversal, custody or views.
    pub(crate) fn semantic_hint_epoch_matches(&self, epoch: i64) -> Result<bool, LogError> {
        let current = self.receive_repair_revision()?;
        if epoch == current {
            return Ok(true);
        }
        let span = self.attachment_cleanup_span.lock().expect("cleanup span");
        Ok(span.is_some_and(|(start, end)| end == current && (start..end).contains(&epoch)))
    }

    // Observe both endpoints under the same writer. Publish only after COMMIT,
    // without holding the span lock over SQL. A gap, reopen or reordered
    // publication can only lose reuse. Bare stores have no participant registry.
    #[track_caller]
    fn attachment_cleanup_transaction<T>(
        &self,
        cleanup: impl FnOnce(&Connection) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        let (result, transition) = self.database.transaction(|c| {
            let before = self.compaction_revisions_on(c).ok();
            let result = cleanup(c)?;
            let transition = before.and_then(|(raw, classified)| {
                let (next, after) = self.compaction_revisions_on(c).ok()?;
                (next.checked_sub(raw) == Some(1) && after == classified)
                    .then_some((raw - classified, next - classified))
            });
            Ok((result, transition))
        })?;
        if let Some((start, end)) = transition {
            let mut span = self.attachment_cleanup_span.lock().expect("cleanup span");
            let floor = span
                .filter(|&(_, prior)| prior == start)
                .map_or(start, |(floor, _)| floor);
            *span = Some((floor, end));
        }
        Ok(result)
    }

    pub(crate) fn drop_small_attachment(&self, file: ConversationId) -> Result<(), LogError> {
        self.attachment_cleanup_transaction(|c| self.drop_conversation_on(c, &file))?;
        self.reap_payload_files()
    }

    /// Hide the complete scope before the first bounded deletion. Its durable
    /// job belongs only to an attachment whose caller authorized reclamation.
    pub(crate) fn retire_attachment(&self, file: ConversationId) -> Result<bool, LogError> {
        self.attachment_cleanup_transaction(|c| {
            if matches!(self.begin_retirement_on(c,&file)?,retirement::RetirementBegin::Absent) {
                return Ok(false);
            }
            c.execute_batch("CREATE TABLE IF NOT EXISTS attachment_retirements(domain BLOB NOT NULL,conversation BLOB NOT NULL,PRIMARY KEY(domain,conversation)) WITHOUT ROWID")?;
            c.execute("INSERT OR IGNORE INTO attachment_retirements VALUES(?1,?2)",params![self.domain.0.as_slice(),file.as_bytes().as_slice()])?;
            Ok(true)
        })
    }

    pub(crate) fn pending_attachment_retirement(&self) -> Result<Option<ConversationId>, LogError> {
        self.database.read(|c| {
            if !c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='attachment_retirements' AND type='table')",[],|row|row.get::<_,bool>(0))? {return Ok(None)}
            let id:Option<[u8;32]>=c.query_row("SELECT conversation FROM attachment_retirements WHERE domain=?1 LIMIT 1",[self.domain.0.as_slice()],|r|r.get(0)).optional()?;
            Ok(id.map(ConversationId::new))
        })
    }

    pub(crate) fn advance_attachment_retirement(
        &self,
        file: ConversationId,
    ) -> Result<bool, LogError> {
        let complete = self.attachment_cleanup_transaction(|c| {
            let scope=params![self.domain.0.as_slice(),file.as_bytes().as_slice()];
            let owned:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM attachment_retirements WHERE domain=?1 AND conversation=?2)",scope,|r|r.get(0))?;
            if !owned {return Ok(true)}
            let complete=match self.resume_retirement_on(c,&file)? {
                Some(token)=>self.reclaim_retirement_on(c,&token,retirement::RetirementBudget {
                    bytes:2*1024*1024,vertices:256,edges:512,auxiliary:256
                })?.complete,
                None=>true,
            };
            if complete {
                c.execute("DELETE FROM attachment_retirements WHERE domain=?1 AND conversation=?2",scope)?;
            }
            Ok(complete)
        })?;
        if complete {
            self.reap_payload_files()?;
        }
        Ok(complete)
    }

    pub(super) fn reap_payload_files(&self) -> Result<(), LogError> {
        let pending=self.database.read(|c|{
            let installed:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='attachment_payload_files' AND type='table')",[],|r|r.get(0))?;
            Ok(installed && c.query_row("SELECT EXISTS(SELECT 1 FROM attachment_payload_files WHERE domain=?1 AND refs=0)",[self.domain.0.as_slice()],|r|r.get(0))?)
        })?;
        if !pending {
            return Ok(());
        }
        self.database.transaction(|c| {
            let mut names =
                c.prepare("SELECT name FROM attachment_payload_files WHERE domain=?1 AND refs=0")?;
            let mut rows = names.query([self.domain.0.as_slice()])?;
            while let Some(row) = rows.next()? {
                let path = self.payload_path(blob(row, 0)?);
                match std::fs::remove_file(&path) {
                    Ok(()) => sync_parent(&path)?,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
            drop(rows);
            c.execute(
                "DELETE FROM attachment_payload_files WHERE domain=?1 AND refs=0",
                [self.domain.0.as_slice()],
            )?;
            Ok(())
        })
    }
}

fn check_file(file: &File) -> Result<(), LogError> {
    let m = file.metadata()?;
    if !m.is_file() {
        return Err(corrupt("attachment payload is not a regular file"));
    }
    crate::storage::profile::require_single_link(file)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(corrupt("redirected attachment payload"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::device::DeviceIdentity;
    use std::io::Write;

    #[test]
    fn staged_attachment_batch_commits_once_and_recovers_after_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let repo =
            EventRepository::new(super::super::tests::database(&dir), EventDomainId([31; 16]))
                .unwrap();
        let identity = DeviceIdentity::generate();
        let event = |seq, parents| {
            super::super::tests::event(&identity, seq, parents, seq, EventKind::Message)
        };
        let first = event(1, vec![]);
        let second = event(2, vec![first.id]);
        let third = event(3, vec![second.id]);
        repo.append_file_chunk(&first).unwrap();
        let mut invalid = third.clone();
        invalid.ciphertext[0] ^= 1;
        assert!(repo.append_file_chunks(&[second.clone(), invalid]).is_err());
        assert_eq!(repo.get(&second.id).unwrap(), None);
        let before = repo.database.successful_write_commits();
        repo.append_file_chunks(&[second.clone(), third.clone()])
            .unwrap();
        assert_eq!(repo.database.successful_write_commits(), before + 1);
        let (name, end) = repo
            .database
            .transaction(|c| repo.payload_location(c, first.conversation_id))
            .unwrap();
        assert_eq!(end, (first.ciphertext.len() * 3) as u64);
        assert_eq!(
            std::fs::metadata(repo.payload_path(name)).unwrap().len(),
            end
        );
        assert_eq!(repo.get(&second.id).unwrap(), Some(second));
        assert_eq!(repo.get(&third.id).unwrap(), Some(third));
    }

    #[cfg(unix)]
    #[test]
    fn sparse_attachment_extent_above_sixty_gib_survives_restart() {
        // Move the committed frontier, then exercise the real append, prefix
        // reader and signed full-body reader at a 64-bit file offset.
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            EventRepository::new(super::super::tests::database(&dir), EventDomainId([11; 16]))
                .unwrap()
        };
        let repo = open();
        let identity = DeviceIdentity::generate();
        let first = super::super::tests::event(&identity, 1, vec![], 1, EventKind::Message);
        repo.append_file_chunk(&first).unwrap();
        let file = first.conversation_id;
        let offset = 60_u64 << 30;
        repo.database
            .transaction(|c| {
                let (name, _) = repo.payload_location(c, file)?;
                OpenOptions::new()
                    .write(true)
                    .open(repo.payload_path(name))?
                    .set_len(offset)?;
                c.execute(
                    "UPDATE attachment_payload_files SET end_offset=?1",
                    [offset as i64],
                )?;
                Ok(())
            })
            .unwrap();
        let next = super::super::tests::event(&identity, 2, vec![first.id], 2, EventKind::Message);
        repo.append_file_chunk(&next).unwrap();
        drop(repo);
        let repo = open();
        let h = EventHeader::of(&next, bincode::serialized_size(&next).unwrap() as usize);
        assert_eq!(
            repo.ciphertext_prefix(&h, 64).unwrap(),
            next.ciphertext[..64]
        );
        assert_eq!(repo.get(&next.id).unwrap(), Some(next));
        repo.drop_conversation(&file).unwrap();
    }

    #[test]
    fn legacy_inline_attachment_retirement_reopens_and_bounds_cleanup_wal() {
        let dir = tempfile::tempdir().unwrap();
        let domain = EventDomainId([12; 16]);
        let open = || EventRepository::new(super::super::tests::database(&dir), domain).unwrap();
        let repo = open();
        let file = ConversationId::new([9; 32]);
        let identity = DeviceIdentity::generate();
        let mut last = None;
        for seq in 1..=512 {
            let event = Event::new(
                &identity,
                file,
                seq,
                last.into_iter().collect(),
                seq,
                seq,
                EventKind::Message,
                vec![23; crate::file::CHUNK_SIZE],
            );
            repo.append(&event).unwrap();
            last = Some(event.id);
        }
        assert!(repo.retire_attachment(file).unwrap());
        assert!(!repo.advance_attachment_retirement(file).unwrap());
        drop(repo);
        let repo = open();
        assert_eq!(repo.pending_attachment_retirement().unwrap(), Some(file));
        let mut peak = 0;
        loop {
            let done = repo.advance_attachment_retirement(file).unwrap();
            peak = peak.max(
                std::fs::metadata(dir.path().join("profile.db-wal"))
                    .unwrap()
                    .len(),
            );
            if done {
                break;
            }
        }
        assert!(peak < 12 * 1024 * 1024, "cleanup WAL {peak}");
        assert_eq!(repo.pending_attachment_retirement().unwrap(), None);
        assert!(repo.get(&last.unwrap()).unwrap().is_none());
        eprintln!("24 MiB legacy inline attachment cleanup: sampled WAL peak={peak}");
    }

    #[test]
    fn attachment_payload_restart_rollback_and_cleanup_bound_database_writes() {
        let dir = tempfile::tempdir().unwrap();
        let domain = EventDomainId([43; 16]);
        let identity = DeviceIdentity::generate();
        let conv = ConversationId::new([7; 32]);
        let repository =
            || EventRepository::new(super::super::tests::database(&dir), domain).unwrap();
        let repo = repository();
        let mut last = None;
        let chunks = 512;
        let mut db_peak = 0;
        let files_size = || {
            ["profile.db", "profile.db-wal"]
                .into_iter()
                .map(|name| std::fs::metadata(dir.path().join(name)).map_or(0, |m| m.len()))
                .sum::<u64>()
        };
        let mut events = Vec::new();
        for seq in 1..=chunks {
            let event = Event::new(
                &identity,
                conv,
                seq,
                last.into_iter().collect(),
                seq,
                seq,
                EventKind::Message,
                vec![seq as u8; crate::file::CHUNK_SIZE],
            );
            if seq == 1 || seq == chunks {
                events.push(event.clone());
            }
            repo.append_file_chunk(&event).unwrap();
            last = Some(event.id);
            db_peak = db_peak.max(files_size());
        }
        let bytes = chunks * (crate::file::CHUNK_SIZE as u64);
        let name = repo
            .database
            .read(|c| Ok(repo.payload_location(c, conv)?.0))
            .unwrap();
        let path = repo.payload_path(name);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), bytes);
        let sql_bytes: i64 = repo
            .database
            .read(|c| {
                Ok(
                    c.query_row("SELECT SUM(length(body)) FROM retained_events", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert!(sql_bytes < bytes as i64 / 100);
        assert!(
            db_peak < bytes / 2,
            "database plus WAL grew to {db_peak} for {bytes} payload bytes"
        );
        drop(repo);
        // Reproduce a durable filesystem write whose SQL transaction did not commit.
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"uncommitted")
            .unwrap();
        let repo = repository();
        for event in &events {
            assert_eq!(repo.get(&event.id).unwrap().as_ref(), Some(event));
        }
        let next = Event::new(
            &identity,
            conv,
            chunks + 1,
            last.into_iter().collect(),
            chunks + 1,
            0,
            EventKind::Message,
            vec![17; 123],
        );
        repo.append_file_chunk(&next).unwrap();
        repo.append_file_chunk(&next).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), bytes + 123);
        assert_eq!(repo.get(&next.id).unwrap(), Some(next.clone()));
        // Corruption must never allow a different plaintext or a positive receipt.
        let mut f = OpenOptions::new().write(true).open(&path).unwrap();
        f.seek(SeekFrom::Start(bytes)).unwrap();
        f.write_all(&[18]).unwrap();
        drop(f);
        assert!(repo.get(&next.id).is_err());
        repo.drop_conversation(&conv).unwrap();
        assert!(!path.exists());
        assert!(files_size() < bytes / 2);
        eprintln!(
            "attachment bytes={bytes}, stored event rows={sql_bytes}, sampled DB+WAL peak={db_peak}, after cleanup={}",
            files_size()
        );
    }
}
