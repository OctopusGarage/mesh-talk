//! Account-scoped file bindings and exact processing evidence on the participant
//! connection. Payloads stay in the existing FILES transcript source.
use crate::{
    eventlog::{ConversationId, Event, EventId, LogError},
    file::AnyManifest,
    node::received_log::ReceivedEntry,
    storage::profile::{
        context::ProfileStorage,
        participant::event_ownership::{self, ParticipantEventOwner},
    },
};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::sync::Arc;

const SCHEMA: &str = "
CREATE TABLE file_book_owners(account BLOB PRIMARY KEY CHECK(length(account)=32), after_ordinal INTEGER CHECK(after_ordinal IS NULL OR after_ordinal>0), imported INTEGER NOT NULL CHECK(imported IN (0,1)), revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>=0)) WITHOUT ROWID;
CREATE TABLE file_book_bindings(account BLOB NOT NULL CHECK(length(account)=32), file BLOB NOT NULL CHECK(length(file)=32), digest BLOB NOT NULL CHECK(length(digest)=32), offers INTEGER NOT NULL CHECK(typeof(offers)='integer' AND offers>=0), PRIMARY KEY(account,file)) WITHOUT ROWID;
CREATE INDEX file_book_live_files ON file_book_bindings(account,file) WHERE offers>0;
CREATE TABLE file_book_offers(account BLOB NOT NULL CHECK(length(account)=32), ordinal INTEGER NOT NULL REFERENCES transcript_rows(ordinal) ON DELETE CASCADE, file BLOB NOT NULL CHECK(length(file)=32), event BLOB NOT NULL CHECK(length(event)=32), parent BLOB NOT NULL CHECK(length(parent)=32), author BLOB NOT NULL CHECK(length(author)=32), PRIMARY KEY(account,ordinal), FOREIGN KEY(account,file) REFERENCES file_book_bindings(account,file)) WITHOUT ROWID;
CREATE INDEX file_book_file_offers ON file_book_offers(account,file,ordinal);
CREATE INDEX file_book_file_authors ON file_book_offers(account,file,author,event);
CREATE INDEX file_book_author_offers ON file_book_offers(account,author,ordinal);
CREATE INDEX file_book_event_offers ON file_book_offers(account,event,ordinal);
CREATE TABLE file_book_reconcile(account BLOB NOT NULL CHECK(length(account)=32),ordinal INTEGER NOT NULL,PRIMARY KEY(account,ordinal)) WITHOUT ROWID;
CREATE TABLE file_book_processed(account BLOB NOT NULL CHECK(length(account)=32), event BLOB NOT NULL CHECK(length(event)=32), PRIMARY KEY(account,event)) WITHOUT ROWID;
";
const TRIGGERS: &[(&str, &str)] = &[
    (
        "file_book_offer_added",
        "CREATE TRIGGER file_book_offer_added AFTER INSERT ON file_book_offers BEGIN UPDATE file_book_bindings SET offers=offers+1 WHERE account=NEW.account AND file=NEW.file; UPDATE file_book_owners SET revision=revision+1 WHERE account=NEW.account; END",
    ),
    (
        "file_book_offer_removed",
        "CREATE TRIGGER file_book_offer_removed AFTER DELETE ON file_book_offers BEGIN UPDATE file_book_bindings SET offers=offers-1 WHERE account=OLD.account AND file=OLD.file; UPDATE file_book_owners SET revision=revision+1 WHERE account=OLD.account; DELETE FROM file_download_pending WHERE account=OLD.account AND file=OLD.file AND EXISTS(SELECT 1 FROM file_book_bindings WHERE account=OLD.account AND file=OLD.file AND offers=0); END",
    ),
    (
        "file_book_suppressed",
        "CREATE TRIGGER file_book_suppressed AFTER INSERT ON transcript_suppression BEGIN DELETE FROM file_book_offers WHERE event=NEW.id AND ordinal IN (SELECT ordinal FROM transcript_rows WHERE kind=3 AND conversation=NEW.conversation AND row_key=NEW.id); DELETE FROM file_book_offers WHERE ordinal IN (SELECT o.ordinal FROM file_identity_headers h JOIN file_identity_aliases a ON a.host=h.host AND a.logical=h.logical JOIN file_book_offers o ON o.event=a.manifest AND o.author=h.author AND o.file=h.file JOIN transcript_rows r ON r.ordinal=o.ordinal AND r.plaintext_sha256=h.manifest_digest WHERE h.host=NEW.conversation AND (h.logical=NEW.id OR a.manifest=NEW.id)); END",
    ),
    (
        "file_book_suppressed_alias",
        "CREATE TRIGGER file_book_suppressed_alias AFTER INSERT ON file_identity_aliases BEGIN DELETE FROM file_book_offers WHERE event=NEW.manifest AND ordinal IN (SELECT o.ordinal FROM file_book_offers o JOIN transcript_rows r ON r.ordinal=o.ordinal JOIN file_identity_headers h ON h.host=NEW.host AND h.logical=NEW.logical AND h.author=o.author AND h.file=o.file AND h.manifest_digest=r.plaintext_sha256 WHERE o.event=NEW.manifest AND EXISTS(SELECT 1 FROM transcript_suppression s WHERE s.conversation=NEW.host AND (s.id=NEW.logical OR s.id=NEW.manifest))); END",
    ),
];
const MAX_BODY: usize = crate::node::transcript_repository::MAX_PAGE_BYTES;
pub(super) fn invalid(message: &str) -> LogError {
    LogError::CorruptFile(message.into())
}
pub(super) fn blob<const N: usize>(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> Result<[u8; N], LogError> {
    row.get_ref(index)?
        .as_blob()
        .map_err(|_| invalid("invalid file-book metadata"))?
        .try_into()
        .map_err(|_| invalid("invalid file-book metadata width"))
}
pub(super) fn active(c: &Connection) -> Result<[u8; 32], LogError> {
    let mut statement =
        c.prepare_cached("SELECT account FROM participant_profile WHERE singleton=1")?;
    let mut rows = statement.query([])?;
    blob(
        rows.next()?
            .ok_or_else(|| invalid("missing file-book authority"))?,
        0,
    )
}
fn binding_digest(manifest: &AnyManifest) -> Result<[u8; 32], LogError> {
    crate::node::files::file_transfer_fingerprint(manifest)
        .ok_or_else(|| invalid("invalid file transfer binding"))
}

pub(in crate::node) const CONSENT_OFFER_PAGE: usize = 8;

// LIMIT 1 can favor an ordinal walk over every offer in the account.
// Seek by the requested key first, even before SQLite has planner statistics.
const FILE_OFFERS_SQL: &str = "SELECT ordinal,event,file,parent,author
    FROM file_book_offers INDEXED BY file_book_file_offers
    WHERE account=CAST(?1 AS BLOB) AND ordinal>CAST(?2 AS INTEGER) AND file=CAST(?4 AS BLOB)
    ORDER BY ordinal LIMIT CAST(?3 AS INTEGER)";
// With both filters, let the planner choose the file/author index for
// sparse or absent authors instead of walking every alias of the file.
const FILE_AUTHOR_OFFERS_SQL: &str = "SELECT ordinal,event,file,parent,author FROM file_book_offers
    WHERE account=?1 AND ordinal>?2 AND file=?4 AND author=?5 ORDER BY ordinal LIMIT ?3";
const AUTHOR_OFFERS_SQL: &str = "SELECT ordinal,event,file,parent,author
    FROM file_book_offers INDEXED BY file_book_author_offers
    WHERE account=CAST(?1 AS BLOB) AND ordinal>CAST(?2 AS INTEGER) AND author=CAST(?5 AS BLOB)
    ORDER BY ordinal LIMIT CAST(?3 AS INTEGER)";
const ALL_OFFERS_SQL: &str = "SELECT ordinal,event,file,parent,author FROM file_book_offers
    WHERE account=CAST(?1 AS BLOB) AND ordinal>CAST(?2 AS INTEGER)
    ORDER BY ordinal LIMIT CAST(?3 AS INTEGER)";

fn page_limit(rows: usize, bytes: usize, charge: usize) -> Result<i64, LogError> {
    if rows == 0 || rows > 128 || bytes == 0 || bytes > MAX_BODY {
        return Err(LogError::InvalidPageBudget);
    }
    if bytes < charge {
        return Err(LogError::PageBudgetTooSmall { required: charge });
    }
    Ok(rows.min(bytes / charge) as i64)
}

#[cfg(test)]
thread_local! {
    pub(in crate::node) static OWNER_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(in crate::node) static OFFER_PAGE_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone)]
pub(crate) struct IndexedFileBook {
    pub(super) profile: Arc<ProfileStorage>,
    pub(super) account: [u8; 32],
    // Early WAL/migration setup may precede adoption publication. Only the
    // recaptured final owner may schedule newly received events.
    pub(super) receive_owner: Option<ParticipantEventOwner>,
    // Bounded volatile retry order; clones share one scheduling owner.
    pub(super) receive_order: Arc<std::sync::Mutex<Vec<EventId>>>,
    pub(super) scope_revisions: Arc<std::sync::Mutex<Option<super::scopes::ScopeRevisions>>>,
    consent_offers: Arc<std::sync::Mutex<std::collections::VecDeque<AuthorOffers>>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileOffer {
    pub ordinal: i64,
    pub event: EventId,
    pub file: ConversationId,
    pub parent: ConversationId,
    pub author: crate::eventlog::Author,
}
// A short page covers the entire range. A full page covers only the first
// request and cannot answer any continuation, even at its last ordinal.
struct AuthorOffers {
    author: crate::eventlog::Author,
    epoch: u64,
    version: u32,
    offers: Vec<FileOffer>,
}
impl IndexedFileBook {
    /// Metadata-only traversal. Each turn releases the profile connection before
    /// the caller processes a row; no payload or history-sized ID list is kept.
    pub(crate) fn offers(
        &self,
        file: Option<ConversationId>,
        author: Option<crate::eventlog::Author>,
    ) -> impl Iterator<Item = Result<FileOffer, LogError>> + use<> {
        let book = self.clone();
        let mut after = None;
        let mut pending = std::collections::VecDeque::new();
        let mut done = false;
        std::iter::from_fn(move || {
            if pending.is_empty() && !done {
                match book.offers_page(file, author, after, 128, 128 * 144) {
                    Ok(page) => {
                        done = page.len() < 128;
                        after = page.last().map(|offer| offer.ordinal).or(after);
                        pending.extend(page);
                    }
                    Err(error) => {
                        done = true;
                        return Some(Err(error));
                    }
                }
            }
            pending.pop_front().map(Ok)
        })
    }
    pub(crate) fn files(&self) -> impl Iterator<Item = Result<ConversationId, LogError>> + use<> {
        let book = self.clone();
        let mut after = None;
        let mut pending = std::collections::VecDeque::new();
        let mut done = false;
        std::iter::from_fn(move || {
            if pending.is_empty() && !done {
                match book.files_page(after, 128, 4096) {
                    Ok(page) => {
                        done = page.len() < 128;
                        after = page.last().copied().or(after);
                        pending.extend(page);
                    }
                    Err(error) => {
                        done = true;
                        return Some(Err(error));
                    }
                }
            }
            pending.pop_front().map(Ok)
        })
    }
    pub(crate) fn begin_reconcile(&self) -> Result<u64, LogError> {
        self.profile.database().transaction(|c| {
            self.check(c)?;
            c.execute(
                "DELETE FROM file_book_reconcile WHERE account=?1",
                [self.account.as_slice()],
            )?;
            Ok(())
        })?;
        self.revision()
    }
    pub(crate) fn stage_revoke(&self, ordinal: i64) -> Result<(), LogError> {
        self.profile.database().transaction(|c| {
            self.check(c)?;
            c.execute(
                "INSERT OR IGNORE INTO file_book_reconcile VALUES(?1,?2)",
                params![self.account.as_slice(), ordinal],
            )?;
            Ok(())
        })
    }
    pub(crate) fn finish_reconcile(&self, revision: u64) -> Result<(), LogError> {
        self.profile.database().transaction(|c| {
            self.check(c)?;
            let current:i64=c.query_row("SELECT revision FROM file_book_owners WHERE account=?1",[self.account.as_slice()],|r|r.get(0))?;
            if u64::try_from(current).ok()!=Some(revision) {return Err(LogError::StaleCursor);}
            c.execute("DELETE FROM file_book_offers WHERE account=?1 AND ordinal IN(SELECT ordinal FROM file_book_reconcile WHERE account=?1)",[self.account.as_slice()])?;
            c.execute("DELETE FROM file_book_reconcile WHERE account=?1",[self.account.as_slice()])?;
            Ok(())
        })
    }
    /// Sent scopes also require a live offer. A presence check needs only
    /// the first validated metadata row, never a full page or a manifest.
    pub(in crate::node) fn has_offer(&self, file: ConversationId) -> Result<bool, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            self.has_offer_on(c, file)
        })
    }

    pub(super) fn has_offer_on(
        &self,
        c: &Connection,
        file: ConversationId,
    ) -> Result<bool, LogError> {
        Ok(!self
            .scan_offers_on(c, Some(file), None, 0, 1, false)?
            .is_empty())
    }

    pub(crate) fn contains_file(&self, file: ConversationId) -> Result<bool, LogError> {
        self.profile.database().read(|c| {self.check(c)?;Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM file_book_bindings WHERE account=?1 AND file=?2 AND offers>0)",params![self.account.as_slice(),file.as_bytes().as_slice()],|r|r.get(0))?)})
    }
    pub(crate) fn profile(&self) -> &Arc<ProfileStorage> {
        &self.profile
    }
    pub(crate) fn accepts(&self, manifest: &AnyManifest) -> Result<bool, LogError> {
        let binding = binding_digest(manifest)?;
        self.profile.database().read(|c| {
            self.check(c)?;
            let stored: Option<Vec<u8>> = c
                .query_row(
                    "SELECT digest FROM file_book_bindings WHERE account=?1 AND file=?2",
                    params![
                        self.account.as_slice(),
                        manifest.file_conv().as_bytes().as_slice()
                    ],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(stored.as_deref().is_none_or(|stored| stored == binding))
        })
    }
    pub(crate) fn has_author(
        &self,
        file: ConversationId,
        author: crate::eventlog::Author,
    ) -> Result<bool, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM file_book_offers WHERE account=?1 AND file=?2 AND author=?3)",params![self.account.as_slice(),file.as_bytes().as_slice(),author.ed25519_pub().as_slice()],|r|r.get(0))?)
        })
    }
    pub(crate) fn authored_offer_parent(
        &self,
        file: ConversationId,
        event: EventId,
        author: &[u8; 32],
    ) -> Result<Option<ConversationId>, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            let mut statement = c.prepare_cached(
                "SELECT parent FROM file_book_offers
                 WHERE account=?1 AND file=?2 AND author=?3 AND event=?4 LIMIT 1",
            )?;
            let mut rows = statement.query(params![
                self.account.as_slice(),
                file.as_bytes().as_slice(),
                author.as_slice(),
                event.as_bytes().as_slice(),
            ])?;
            rows.next()?
                .map(|row| Ok(ConversationId::new(blob(row, 0)?)))
                .transpose()
        })
    }
    pub(crate) fn has_manifest_event(
        &self,
        file: ConversationId,
        event: EventId,
    ) -> Result<bool, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            Ok(self.manifest_ordinal_on(c, file, event)?.is_some())
        })
    }

    pub(super) fn manifest_ordinal_on(
        &self,
        c: &Connection,
        file: ConversationId,
        event: EventId,
    ) -> Result<Option<i64>, LogError> {
        Ok(c.prepare_cached(MANIFEST_ORDINAL_SQL)?
            .query_row(
                params![
                    self.account.as_slice(),
                    event.as_bytes().as_slice(),
                    file.as_bytes().as_slice()
                ],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub(crate) fn mark_processed(&self, event: EventId) -> Result<(), LogError> {
        self.profile.database().transaction(|c| {
            self.check(c)?;
            mark_processed_on(c, event)
        })
    }
    pub(crate) fn revision(&self) -> Result<u64, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            let revision: i64 = c
                .prepare_cached("SELECT revision FROM file_book_owners WHERE account=?1")?
                .query_row([self.account.as_slice()], |r| r.get(0))?;
            u64::try_from(revision).map_err(|_| invalid("invalid file eligibility revision"))
        })
    }
    pub(crate) fn eligible_ordinal(&self, ordinal: i64) -> Result<bool, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_book_offers WHERE account=?1 AND ordinal=?2)",
                params![self.account.as_slice(), ordinal],
                |r| r.get(0),
            )?)
        })
    }
    pub(crate) fn offer_for_entry(
        &self,
        entry: &ReceivedEntry,
    ) -> Result<Option<FileOffer>, LogError> {
        let digest: [u8; 32] = Sha256::digest(&entry.plaintext).into();
        self.profile.database().read(|c| {
            self.check(c)?;
            let mut statement = c.prepare_cached("SELECT o.ordinal,o.event,o.file,o.parent,o.author FROM file_book_offers o JOIN transcript_rows r ON r.ordinal=o.ordinal WHERE o.account=?1 AND r.kind=3 AND r.conversation=?2 AND r.row_key=?3 AND r.plaintext_sha256=?4 LIMIT 1")?;
            let mut rows=statement.query(params![self.account.as_slice(),entry.conversation.as_bytes().as_slice(),entry.event_id.as_bytes().as_slice(),digest.as_slice()])?;
            rows.next()?.map(|row| Ok(FileOffer { ordinal:row.get(0)?,event:EventId::new(blob(row,1)?),file:ConversationId::new(blob(row,2)?),parent:ConversationId::new(blob(row,3)?),author:crate::eventlog::Author::from_ed25519(blob(row,4)?) })).transpose()
        })
    }
    pub(crate) fn files_page(
        &self,
        after: Option<ConversationId>,
        rows: usize,
        bytes: usize,
    ) -> Result<Vec<ConversationId>, LogError> {
        let limit = page_limit(rows, bytes, 32)?;
        self.profile.database().read(|c| {
            self.check(c)?;
            let mut statement = c.prepare_cached("SELECT file FROM file_book_bindings WHERE account=?1 AND offers>0 AND file>coalesce(?2,x'') ORDER BY file LIMIT ?3")?;
            let mut rows = statement.query(params![self.account.as_slice(),after.as_ref().map(|id|id.as_bytes().as_slice()),limit])?;
            let mut result = Vec::new();
            while let Some(row) = rows.next()? { result.push(ConversationId::new(blob(row,0)?)); }
            Ok(result)
        })
    }
    pub(crate) fn offers_page(
        &self,
        file: Option<ConversationId>,
        author: Option<crate::eventlog::Author>,
        after: Option<i64>,
        rows: usize,
        bytes: usize,
    ) -> Result<Vec<FileOffer>, LogError> {
        let limit = page_limit(rows, bytes, 144)?;
        self.scan_offers(file, author, after.unwrap_or(0), limit, false)
    }

    /// Only consent discovery wraps. A short complete author page can answer
    /// both the empty suffix and the first page under one owner/version check.
    pub(in crate::node) fn wrapping_author_offers_page(
        &self,
        author: crate::eventlog::Author,
        after: i64,
    ) -> Result<Vec<FileOffer>, LogError> {
        self.scan_offers(None, Some(author), after, CONSENT_OFFER_PAGE as i64, true)
    }

    /// Share the consent cursor's connection only for the exact account
    /// incarnation already checked on it. Migration handles and independent
    /// profiles must pass the file book's own check on their own connection.
    pub(in crate::node) fn consent_page_on(
        &self,
        c: &Connection,
        profile: &Arc<ProfileStorage>,
        owner: &ParticipantEventOwner,
        author: crate::eventlog::Author,
        position: i64,
    ) -> Result<Option<Vec<FileOffer>>, LogError> {
        if !Arc::ptr_eq(profile, &self.profile)
            || self.receive_owner.as_ref() != Some(owner)
            || !c.is_autocommit()
        {
            return Ok(None);
        }
        self.scan_offers_on(
            c,
            None,
            Some(author),
            position,
            CONSENT_OFFER_PAGE as i64,
            true,
        )
        .map(Some)
    }

    fn scan_offers(
        &self,
        file: Option<ConversationId>,
        author: Option<crate::eventlog::Author>,
        after: i64,
        limit: i64,
        wrap: bool,
    ) -> Result<Vec<FileOffer>, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            self.scan_offers_on(c, file, author, after, limit, wrap)
        })
    }

    fn scan_offers_on(
        &self,
        c: &Connection,
        file: Option<ConversationId>,
        author: Option<crate::eventlog::Author>,
        after: i64,
        limit: i64,
        wrap: bool,
    ) -> Result<Vec<FileOffer>, LogError> {
        let source = if file.is_none()
            && author.is_some()
            && limit == CONSENT_OFFER_PAGE as i64
            && c.is_autocommit()
        {
            author
                .zip(crate::storage::database::EncryptedDatabase::main_data_version_on(c)?)
                .map(|(author, version)| (author, self.profile.database().source_epoch(), version))
        } else {
            None
        };
        let read = |after: i64| -> Result<Vec<FileOffer>, LogError> {
            if let Some((author, epoch, version)) = source
                && let Some(page) = self
                    .consent_offers
                    .lock()
                    .expect("consent offer cache")
                    .iter()
                    .find(|page| {
                        page.author == author && page.epoch == epoch && page.version == version
                    })
                && (page.offers.len() < CONSENT_OFFER_PAGE || after == 0)
            {
                // Only a short first page proves there is no later offer.
                if wrap
                    && page
                        .offers
                        .last()
                        .is_none_or(|offer| offer.ordinal <= after)
                {
                    return Ok(page.offers.clone());
                }
                return Ok(page
                    .offers
                    .iter()
                    .filter(|offer| offer.ordinal > after)
                    .copied()
                    .collect());
            }
            #[cfg(test)]
            OFFER_PAGE_QUERIES.with(|count| count.set(count.get() + 1));
            let sql = match (file, author) {
                (Some(_), Some(_)) => FILE_AUTHOR_OFFERS_SQL,
                (Some(_), None) => FILE_OFFERS_SQL,
                (None, Some(_)) => AUTHOR_OFFERS_SQL,
                (None, None) => ALL_OFFERS_SQL,
            };
            let mut statement = c.prepare_cached(sql)?;
            statement.raw_bind_parameter(1, self.account.as_slice())?;
            statement.raw_bind_parameter(2, after)?;
            statement.raw_bind_parameter(3, limit)?;
            if let Some(file) = file {
                statement.raw_bind_parameter(4, file.as_bytes().as_slice())?;
            }
            if let Some(author) = author {
                statement.raw_bind_parameter(5, author.ed25519_pub().as_slice())?;
            }
            let mut rows = statement.raw_query();
            let mut result = Vec::new();
            while let Some(row) = rows.next()? {
                result.push(FileOffer {
                    ordinal: row.get(0)?,
                    event: EventId::new(blob(row, 1)?),
                    file: ConversationId::new(blob(row, 2)?),
                    parent: ConversationId::new(blob(row, 3)?),
                    author: crate::eventlog::Author::from_ed25519(blob(row, 4)?),
                });
            }
            if let Some((author, epoch, version)) = source
                && after == 0
            {
                let mut pages = self.consent_offers.lock().expect("consent offer cache");
                pages.retain(|page| {
                    page.author != author && page.epoch == epoch && page.version == version
                });
                if pages.len() == 16 {
                    pages.pop_front();
                }
                pages.push_back(AuthorOffers {
                    author,
                    epoch,
                    version,
                    offers: result.clone(),
                });
            }
            Ok(result)
        };
        let result = read(after)?;
        if wrap && result.is_empty() && after != 0 {
            read(0)
        } else {
            Ok(result)
        }
    }

    /// None means migration is complete; Some(None) starts the first bounded turn.
    pub(crate) fn import_position(&self) -> Result<Option<Option<i64>>, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            let (after, done): (Option<i64>, bool) = c.query_row(
                "SELECT after_ordinal,imported FROM file_book_owners WHERE account=?1",
                [self.account.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok((!done).then_some(after))
        })
    }
    /// Call inside the same transaction as the accepted migration row. Erased
    /// or invalid rows advance only this checkpoint, never processing evidence.
    pub(crate) fn advance_import_on(
        &self,
        c: &Connection,
        before: Option<i64>,
        after: Option<i64>,
    ) -> Result<(), LogError> {
        self.check(c)?;
        if after.is_some_and(|next| next <= before.unwrap_or(0)) {
            return Err(LogError::StaleCursor);
        }
        let changed = c.execute("UPDATE file_book_owners SET after_ordinal=coalesce(?1,after_ordinal),imported=?2 WHERE account=?3 AND imported=0 AND after_ordinal IS ?4", params![after, i64::from(after.is_none()), self.account.as_slice(), before])?;
        if changed != 1 {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }
    pub(crate) fn open(profile: Arc<ProfileStorage>) -> Result<Self, LogError> {
        let (account, receive_owner) = profile.database().transaction(|c| {
            let present: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='file_book_owners')",
                [],
                |r| r.get(0),
            )?;
            if !present {
                c.execute_batch(SCHEMA)?;
                c.execute_batch(super::work::SCHEMA)?;
                for (_, sql) in TRIGGERS {
                    c.execute_batch(sql)?;
                }
            }
            crate::storage::profile::manifest::validate_ddl(c, SCHEMA)?;
            crate::storage::profile::manifest::validate_ddl(c, super::work::SCHEMA)?;
            for (name, sql) in TRIGGERS {
                let actual: Option<String> = c
                    .query_row(
                        "SELECT sql FROM sqlite_master WHERE type='trigger' AND name=?1",
                        [name],
                        |r| r.get(0),
                    )
                    .optional()?;
                if actual.as_deref() != Some(*sql) {
                    return Err(invalid("incompatible file-book deletion projection"));
                }
            }
            let account = active(c)?;
            super::historical::initialize_on(c)?;
            super::retention::initialize_on(c)?;
            super::custody_dispatch::initialize_on(c)?;
            super::receiving::initialize_on(c, &account)?;
            // Only the initial account may import the old unnamespaced source.
            // A newly adopted account starts with no offers.
            c.execute(
                "INSERT OR IGNORE INTO file_book_owners VALUES(?1,NULL,?2,0)",
                params![account.as_slice(), i64::from(present)],
            )?;
            c.execute(
                "INSERT OR IGNORE INTO file_download_scan VALUES(?1,NULL,NULL,0,1)",
                [account.as_slice()],
            )?;
            let loaded = crate::identity::account::AccountPublic {
                ed25519_pub: account,
            };
            let receive_owner = match event_ownership::capture_event_owner_on(c, &loaded) {
                Ok(owner) => Some(owner),
                Err(LogError::StaleCursor) => None,
                Err(error) => return Err(error),
            };
            Ok((account, receive_owner))
        })?;
        Ok(Self {
            profile,
            account,
            receive_owner,
            receive_order: Arc::default(),
            consent_offers: Arc::default(),
            scope_revisions: Arc::default(),
        })
    }
    pub(super) fn check(&self, c: &Connection) -> Result<(), LogError> {
        #[cfg(test)]
        OWNER_CHECKS.set(OWNER_CHECKS.get() + 1);
        if let Some(owner) = &self.receive_owner {
            return event_ownership::check_event_owner_on(c, owner);
        }
        // A temporary migration handle becomes stale once adoption publishes,
        // even when the final account happens to have the same public key.
        let migration: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM participant_profile WHERE singleton=1 AND account=?1 AND bootstrap_previous IS NOT NULL)", [self.account.as_slice()], |r|r.get(0))?;
        if migration {
            Ok(())
        } else {
            Err(LogError::StaleCursor)
        }
    }
    #[track_caller]
    pub(crate) fn manifest(
        &self,
        file: impl std::borrow::Borrow<ConversationId>,
    ) -> Result<Option<AnyManifest>, LogError> {
        self.manifest_for_offer(*file.borrow(), None)
    }

    /// Qualify the exact offer before copying a body. Equivalent offers
    /// still share the file's canonical manifest, including its display name.
    #[track_caller]
    pub(in crate::node) fn manifest_for_offer(
        &self,
        file: ConversationId,
        event: Option<EventId>,
    ) -> Result<Option<AnyManifest>, LogError> {
        let snapshot = self.profile.database().read(|c| {
            self.check(c)?;
            manifest_snapshot_on(c, &self.account, file, event)
        })?;
        snapshot.map(ManifestSnapshot::validate).transpose()
    }
    /// A retained group offer was authenticated before completion handling.
    /// Read the current scope and the canonical binding under the same profile
    /// guard when possible. Neither the log nor the connection owns decoding.
    #[track_caller]
    pub(in crate::node) fn retained_offer_snapshot(
        &self,
        file: ConversationId,
        event: &Event,
        log: &crate::eventlog::PersistentEventLog,
    ) -> Result<Option<RetainedOfferSnapshot>, LogError> {
        let database = self.profile.database();
        let shared = log
            .repository()
            .is_ok_and(|repo| repo.uses_database(database));
        let Some((binding, visible)) = database.read(|c| {
            self.check(c)?;
            let Some(binding) = manifest_snapshot_on(c, &self.account, file, Some(event.id))?
            else {
                return Ok(None);
            };
            let visible = if shared {
                let repository = log.repository_for_read(&event.id)?;
                Some(
                    repository.active_event_conversation_on(c, &event.id)?
                        == Some(event.conversation_id),
                )
            } else {
                None
            };
            Ok(Some((binding, visible)))
        })?
        else {
            return Ok(None);
        };
        // A different profile or legacy log must use its own reader only
        // after releasing this connection.
        let visible = match visible {
            Some(visible) => visible,
            None => log.event_conversation(&event.id)? == Some(event.conversation_id),
        };
        Ok(Some(RetainedOfferSnapshot { binding, visible }))
    }

    /// Pure keyset projection of existing pending work. Bound file rows before
    /// reading any manifest body; never rotate tickets or acknowledge work.
    pub(crate) fn download_demand_page(
        &self,
        after: Option<ConversationId>,
        limit: usize,
    ) -> Result<(Vec<AnyManifest>, Option<ConversationId>), LogError> {
        if limit == 0 || limit > crate::node::Node::MAX_STICKER_DEMAND_ROWS {
            return Err(LogError::InvalidPageBudget);
        }
        self.profile.database().read(|c| {
            self.check(c)?;
            let mut statement = c.prepare_cached("SELECT file FROM file_download_pending WHERE account=?1 AND file>coalesce(?2,x'') ORDER BY file LIMIT ?3")?;
            let mut rows = statement.query(params![self.account.as_slice(), after.as_ref().map(|id|id.as_bytes().as_slice()), limit as i64])?;
            let mut files = Vec::with_capacity(limit);
            while let Some(row) = rows.next()? { files.push(ConversationId::new(blob(row,0)?)); }
            drop(rows);
            drop(statement);
            let next = (files.len() == limit).then(|| *files.last().expect("nonempty bounded page"));
            let mut manifests = Vec::new();
            for file in files {
                // Validate one body at a time to keep the page memory bound.
                if let Some(snapshot) = manifest_snapshot_on(c, &self.account, file, None)? {
                    manifests.push(snapshot.validate()?);
                }
            }
            Ok((manifests,next))
        })
    }

    pub(crate) fn processed(&self, event: EventId) -> Result<bool, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_book_processed WHERE account=?1 AND event=?2)",
                params![self.account.as_slice(), event.as_bytes().as_slice()],
                |r| r.get(0),
            )?)
        })
    }
}
const MANIFEST_ORDINAL_SQL: &str = "
    SELECT ordinal FROM file_book_offers INDEXED BY file_book_event_offers
    WHERE account=?1 AND event=?2 AND file=?3 ORDER BY ordinal LIMIT 1";
// The event qualifies the file, but the earliest retained offer owns its display
// metadata. Keep a bad length visible as NULL so corruption cannot look like a
// missing offer or cause SQLite to return the oversized body.
// Cast parameter values, leaving the indexed columns bare, so STAT4
// does not recompile this fixed plan as file and event keys change.
const MANIFEST_BODY_SQL: &str = "
    SELECT r.body_bytes,r.plaintext_sha256,f.digest,
           CASE WHEN r.body_bytes BETWEEN 1 AND ?3
                     AND typeof(b.plaintext)='blob' AND length(b.plaintext)=r.body_bytes
                THEN b.plaintext END
    FROM file_book_offers o INDEXED BY file_book_file_offers
    JOIN transcript_rows r ON r.ordinal=o.ordinal
    JOIN transcript_bodies b ON b.ordinal=o.ordinal
    JOIN file_book_bindings f ON f.account=o.account AND f.file=o.file
    WHERE o.account=CAST(?1 AS BLOB) AND o.file=CAST(?2 AS BLOB)
      AND (CAST(?4 AS BLOB) IS NULL OR EXISTS (
          SELECT 1 FROM file_book_offers exact INDEXED BY file_book_event_offers
          WHERE exact.account=CAST(?1 AS BLOB) AND exact.event=CAST(?4 AS BLOB) AND exact.file=CAST(?2 AS BLOB)
      ))
    ORDER BY o.ordinal LIMIT 1";

#[cfg(test)]
thread_local! {
    pub(in crate::node) static MANIFEST_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(in crate::node) static MANIFEST_BODY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// One active upload may reuse decoding of a chunk manifest. No retained
// body, authorization or availability decision survives the attempt.
#[derive(PartialEq, Eq)]
pub(in crate::node) struct ChunkManifestProof {
    file: ConversationId,
    source_digest: [u8; 32],
    expected_binding: [u8; 32],
}

pub(in crate::node) enum CustodySource {
    Chunks(u32),
    Ranges(Box<AnyManifest>),
}

pub(in crate::node) struct RetainedOfferSnapshot {
    binding: ManifestSnapshot,
    visible: bool,
}

impl RetainedOfferSnapshot {
    pub(in crate::node) fn validate(self) -> Result<Option<AnyManifest>, LogError> {
        // A missing event cannot hide corruption in a retained file binding.
        Ok(self.visible.then_some(self.binding.validate()?))
    }
}

struct ManifestSnapshot {
    file: ConversationId,
    body: Vec<u8>,
    source_digest: [u8; 32],
    expected_binding: [u8; 32],
}

fn manifest_snapshot_on(
    c: &Connection,
    account: &[u8; 32],
    file: ConversationId,
    event: Option<EventId>,
) -> Result<Option<ManifestSnapshot>, LogError> {
    let mut statement = c.prepare_cached(MANIFEST_BODY_SQL)?;
    let mut rows = statement.query(params![
        account.as_slice(),
        file.as_bytes().as_slice(),
        MAX_BODY as i64,
        event.as_ref().map(|id| id.as_bytes().as_slice()),
    ])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let declared: i64 = row.get(0)?;
    let rusqlite::types::ValueRef::Blob(body) = row.get_ref(3)? else {
        return Err(invalid("invalid file manifest allocation charge"));
    };
    if body.is_empty()
        || body.len() > MAX_BODY
        || usize::try_from(declared).ok() != Some(body.len())
    {
        return Err(invalid("invalid file manifest allocation charge"));
    }
    let source_digest = blob(row, 1)?;
    let expected_binding = blob(row, 2)?;
    #[cfg(test)]
    MANIFEST_BODY_READS.set(MANIFEST_BODY_READS.get() + 1);
    Ok(Some(ManifestSnapshot {
        file,
        body: body.to_vec(),
        source_digest,
        expected_binding,
    }))
}

impl IndexedFileBook {
    #[track_caller]
    pub(in crate::node) fn custody_source(
        &self,
        file: ConversationId,
        attempt: &std::sync::OnceLock<ChunkManifestProof>,
    ) -> Result<Option<CustodySource>, LogError> {
        let (snapshot, retained) = self.profile.database().read(|c| {
            self.check(c)?;
            let snapshot = manifest_snapshot_on(c, &self.account, file, None)?;
            let retained = if snapshot
                .as_ref()
                .is_some_and(|s| attempt.get() == Some(&s.proof()))
            {
                Some(self.retention_on(c, file)?)
            } else {
                None
            };
            Ok((snapshot, retained))
        })?;
        let Some(snapshot) = snapshot else {
            return Ok(None);
        };
        // Hash the actual bounded bytes outside the connection on every hit.
        // Missing or replaced bytes cannot inherit an earlier validation.
        if let Some(retained) = retained {
            snapshot.check_body()?;
            return Ok(retained.map(|r| CustodySource::Chunks(r.chunks)));
        }
        let proof = snapshot.proof();
        let manifest = snapshot.validate()?;
        if manifest.uses_verified_ranges() {
            return Ok(Some(CustodySource::Ranges(Box::new(manifest))));
        }
        let _ = attempt.set(proof);
        Ok(self
            .retention_for(file)?
            .map(|r| CustodySource::Chunks(r.chunks)))
    }
}

impl ManifestSnapshot {
    fn proof(&self) -> ChunkManifestProof {
        ChunkManifestProof {
            file: self.file,
            source_digest: self.source_digest,
            expected_binding: self.expected_binding,
        }
    }

    fn check_body(&self) -> Result<(), LogError> {
        if <[u8; 32]>::from(Sha256::digest(&self.body)) != self.source_digest {
            return Err(invalid("file binding disagrees with retained body"));
        }
        Ok(())
    }

    fn validate(self) -> Result<AnyManifest, LogError> {
        self.check_body()?;
        let Self {
            file,
            body,
            expected_binding,
            ..
        } = self;
        #[cfg(test)]
        MANIFEST_DECODES.set(MANIFEST_DECODES.get() + 1);
        let manifest = crate::node::files::validated_manifest(&body)
            .ok_or_else(|| invalid("invalid file transfer binding"))?;
        if binding_digest(&manifest)? != expected_binding {
            return Err(invalid("file binding disagrees with retained body"));
        }
        if manifest.file_conv() != file {
            return Err(invalid("file binding changed conversation"));
        }
        Ok(manifest)
    }
}
pub(crate) fn mark_processed_on(c: &Connection, event: EventId) -> Result<(), LogError> {
    let account = active(c)?;
    c.execute(
        "INSERT OR IGNORE INTO file_book_processed VALUES(?1,?2)",
        params![account.as_slice(), event.as_bytes().as_slice()],
    )?;
    c.execute(
        "DELETE FROM file_receive_pending WHERE account=?1 AND event=?2",
        params![account.as_slice(), event.as_bytes().as_slice()],
    )?;
    Ok(())
}
/// The caller has already installed the exact FILES body in this transaction.
/// Retained signed evidence is mandatory; this projection introduces no new WAL.
pub(crate) fn install_on(
    c: &Connection,
    entry: &ReceivedEntry,
    original: &Event,
) -> Result<bool, LogError> {
    let account = active(c)?;
    let manifest = crate::node::files::eligible_manifest_row(entry, Some(original), None)
        .ok_or_else(|| {
            LogError::AdmissionRejected("invalid retained signed file binding".into())
        })?;
    if crate::node::file_message_identity::IndexedFileMessageIdentities::row_suppressed_on(
        c, entry,
    )? {
        mark_processed_on(c, entry.event_id)?;
        return Ok(false);
    }
    let binding = binding_digest(&manifest)?;
    let old: Option<Vec<u8>> = c
        .query_row(
            "SELECT digest FROM file_book_bindings WHERE account=?1 AND file=?2",
            params![
                account.as_slice(),
                manifest.file_conv().as_bytes().as_slice()
            ],
            |r| r.get(0),
        )
        .optional()?;
    if old.as_deref().is_some_and(|old| old != binding) {
        return Err(LogError::AdmissionRejected(
            "conflicting file conversation binding".into(),
        ));
    }
    let mut statement=c.prepare_cached("SELECT ordinal,plaintext_sha256 FROM transcript_rows WHERE kind=3 AND conversation=?1 AND row_key=?2")?;
    let mut rows = statement.query(params![
        entry.conversation.as_bytes().as_slice(),
        entry.event_id.as_bytes().as_slice()
    ])?;
    let row = rows
        .next()?
        .ok_or_else(|| invalid("file binding has no durable body"))?;
    let ordinal: i64 = row.get(0)?;
    if blob::<32>(row, 1)? != <[u8; 32]>::from(Sha256::digest(&entry.plaintext)) {
        return Err(invalid("file binding source disagrees with body"));
    }
    drop(rows);
    c.execute(
        "INSERT OR IGNORE INTO file_book_bindings VALUES(?1,?2,?3,0)",
        params![
            account.as_slice(),
            manifest.file_conv().as_bytes().as_slice(),
            binding.as_slice()
        ],
    )?;
    let fresh = c.execute(
        "INSERT OR IGNORE INTO file_book_offers VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            account.as_slice(),
            ordinal,
            manifest.file_conv().as_bytes().as_slice(),
            entry.event_id.as_bytes().as_slice(),
            original.conversation_id.as_bytes().as_slice(),
            original.author.ed25519_pub().as_slice()
        ],
    )? != 0;
    super::retention::record_on(c, &account, ordinal, entry.wall_clock, &manifest)?;
    if fresh {
        super::work::enqueue_on(c, manifest.file_conv())?;
    }
    mark_processed_on(c, entry.event_id)?;
    Ok(fresh)
}

#[cfg(test)]
impl IndexedFileBook {
    pub(crate) fn file_convs(&self) -> Vec<ConversationId> {
        self.files().collect::<Result<_, _>>().unwrap()
    }
    pub(crate) fn manifest_events(&self, file: ConversationId) -> Vec<EventId> {
        self.offers(Some(file), None)
            .map(|offer| offer.map(|offer| offer.event))
            .collect::<Result<_, _>>()
            .unwrap()
    }
    pub(crate) fn is_emitted(&self, id: &EventId) -> bool {
        self.processed(*id).unwrap()
    }
    pub(crate) fn pending_for_test(&self, file: ConversationId) -> bool {
        self.profile.database().read(|c|Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM file_download_pending WHERE account=?1 AND file=?2)",params![self.account.as_slice(),file.as_bytes().as_slice()],|r|r.get(0))?)).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        eventlog::EventKind,
        identity::{account::Account, device::DeviceIdentity},
        node::{
            filebook::CustodySettlement,
            received_store::ReceivedStore,
            transcript_repository::{FILES, TranscriptRepository},
        },
        storage::profile::ProfileStorageLease,
    };

    struct Fixture {
        root: tempfile::TempDir,
        device: DeviceIdentity,
        account: Account,
        book: IndexedFileBook,
        records: ReceivedStore,
    }
    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let device = DeviceIdentity::generate();
            let account = Account::generate();
            let (book, records) = Self::open(root.path(), &device, &account);
            Self {
                root,
                device,
                account,
                book,
                records,
            }
        }
        fn open(
            path: &std::path::Path,
            device: &DeviceIdentity,
            account: &Account,
        ) -> (IndexedFileBook, ReceivedStore) {
            let profile = ProfileStorage::open_participant(
                ProfileStorageLease::acquire(path).unwrap(),
                &device.public(),
                &account.public(),
                &path.join("messages.log"),
                &path.join("sent.log"),
                "pw",
            )
            .unwrap();
            profile.complete_participant("pw", None).unwrap();
            drop(
                crate::eventlog::persist::PersistentEventLog::open_profile(profile.clone(), "pw")
                    .unwrap(),
            );
            let records = ReceivedStore::file_cards_from_profile(
                profile.clone(),
                &path.join("files.log"),
                "pw",
            )
            .unwrap();
            crate::node::file_message_identity::IndexedFileMessageIdentities::from_profile(
                profile.clone(),
                &path.join("file-identities.log"),
                "pw",
            )
            .unwrap();
            (IndexedFileBook::open(profile).unwrap(), records)
        }
        fn fixture(&self, n: u8) -> (ReceivedEntry, Event, AnyManifest) {
            let manifest = crate::file::FileManifest {
                name: "retained.txt".into(),
                size: 3,
                mime: "text/plain".into(),
                checksum: [5; 32],
                file_key: [6; 32],
                file_conv: ConversationId::new([n; 32]),
                chunk_count: 1,
            };
            let original = Event::new(
                &self.device,
                ConversationId::new([250; 32]),
                1,
                vec![],
                1,
                42,
                EventKind::FileManifest,
                vec![n],
            );
            let entry = ReceivedEntry {
                event_id: original.id,
                conversation: original.conversation_id,
                from: self.device.user_id(),
                wall_clock: 42,
                plaintext: manifest.encode(),
            };
            (entry, original, AnyManifest::V1(manifest))
        }
        fn install(
            c: &Connection,
            entry: &ReceivedEntry,
            original: &Event,
        ) -> Result<bool, LogError> {
            TranscriptRepository::put_on(
                c,
                FILES,
                entry.conversation,
                entry.event_id.as_bytes(),
                entry.wall_clock,
                0,
                &entry.from,
                &entry.plaintext,
                false,
                false,
            )?;
            install_on(c, entry, original)
        }
    }

    #[test]
    fn group_custody_dispatch_exact_demand_is_durable_and_read_only_when_settled() {
        let f = Fixture::new();
        let (entry, original, manifest) = f.fixture(71);
        f.book
            .profile
            .database()
            .transaction(|c| Fixture::install(c, &entry, &original))
            .unwrap();
        let file = manifest.file_conv();
        let recipient = DeviceIdentity::generate().public();
        let demand = Some(EventId::new([81; 32]));
        assert!(
            !f.book
                .attachment_custody_settled(file, entry.event_id, &recipient, None)
                .unwrap()
        );
        let before = OWNER_CHECKS.get();
        assert_eq!(
            f.book
                .settle_attachment_custody(file, entry.event_id, &recipient, None)
                .unwrap(),
            CustodySettlement::Changed
        );
        assert_eq!(
            OWNER_CHECKS.get() - before,
            2,
            "one read and one write recheck"
        );
        assert!(
            !f.book
                .attachment_custody_settled(file, entry.event_id, &recipient, demand)
                .unwrap()
        );
        let before = OWNER_CHECKS.get();
        assert_eq!(
            f.book
                .settle_attachment_custody(file, entry.event_id, &recipient, demand)
                .unwrap(),
            CustodySettlement::Changed
        );
        assert_eq!(OWNER_CHECKS.get() - before, 2);
        assert!(
            !f.book
                .attachment_custody_settled(file, entry.event_id, &recipient, None)
                .unwrap()
        );
        let database = f.book.profile.database();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        let before = OWNER_CHECKS.get();
        for _ in 0..16 {
            assert!(
                f.book
                    .attachment_custody_settled(file, entry.event_id, &recipient, demand)
                    .unwrap()
            );
            assert_eq!(
                f.book
                    .settle_attachment_custody(file, entry.event_id, &recipient, demand)
                    .unwrap(),
                CustodySettlement::Unchanged
            );
        }
        assert_eq!(
            OWNER_CHECKS.get() - before,
            32,
            "one read per observation or repeated acceptance"
        );
        assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), changes);
        assert_eq!(database.successful_write_commits(), commits);
        let check = super::super::DispatchCheck {
            file,
            manifest: entry.event_id,
            recipient: &recipient,
            demand,
        };
        assert_eq!(
            f.book
                .attachment_custody_page(&[
                    check,
                    super::super::DispatchCheck {
                        demand: None,
                        ..check
                    },
                    check
                ])
                .unwrap(),
            vec![true, false, true]
        );
        let Fixture {
            root,
            device,
            account,
            book,
            records,
        } = f;
        drop(book);
        drop(records);
        let (book, _) = Fixture::open(root.path(), &device, &account);
        assert!(
            book.attachment_custody_settled(file, entry.event_id, &recipient, demand)
                .unwrap()
        );
        assert_eq!(
            book.settle_attachment_custody(file, entry.event_id, &recipient, demand)
                .unwrap(),
            CustodySettlement::Unchanged
        );
    }

    #[test]
    fn group_custody_dispatch_queries_seek_the_exact_offer_and_file() {
        use super::super::custody_dispatch::{
            CARD_CUSTODY_SQL, DISPATCH_STATE_SQL, DispatchCheck, dispatch_page_sql,
        };
        use rusqlite::StatementStatus;

        let f = Fixture::new();
        let db = f.book.profile.database();
        let recipient = DeviceIdentity::generate().public();
        let rows: Vec<_> = (1..=64).map(|n| f.fixture(n)).collect();
        db.transaction(|c| {
            for (entry, original, _) in &rows {
                Fixture::install(c, entry, original)?;
            }
            assert_eq!(
                c.execute(
                    "INSERT INTO file_book_custody_dispatch
                 SELECT account,ordinal,?1,?2,NULL FROM file_book_offers WHERE account=?3",
                    params![
                        recipient.ed25519_pub.as_slice(),
                        recipient.x25519_pub.as_slice(),
                        f.book.account.as_slice()
                    ],
                )?,
                rows.len()
            );
            Ok(())
        })
        .unwrap();
        db.read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();
        let (entry, event, manifest) = rows.last().unwrap();
        let file = manifest.file_conv();
        let missing = ConversationId::new([99; 32]);
        let unknown = EventId::new([100; 32]);
        let hit = DispatchCheck {
            file,
            manifest: entry.event_id,
            recipient: &recipient,
            demand: None,
        };
        let mut checks = [hit; 16];
        checks[0].file = missing;
        checks[1].manifest = unknown;
        checks[2].demand = Some(unknown);
        let mut other_x = recipient.clone();
        other_x.x25519_pub[0] ^= 1;
        checks[3].recipient = &other_x;
        let mut other_ed = recipient.clone();
        other_ed.ed25519_pub[0] ^= 1;
        checks[4].recipient = &other_ed;
        let before = OWNER_CHECKS.get();
        let commits = db.successful_write_commits();
        assert!(f.book.attachment_custody_page(&[]).unwrap().is_empty());
        assert!(matches!(
            f.book.attachment_custody_page(&[hit; 17]),
            Err(LogError::InvalidPageBudget)
        ));
        assert_eq!(OWNER_CHECKS.get(), before);
        let mut expected = (0..16).map(|slot| slot >= 5).collect::<Vec<_>>();
        for _ in 0..2 {
            assert_eq!(f.book.attachment_custody_page(&checks).unwrap(), expected);
            checks.rotate_left(5);
            expected.rotate_left(5);
        }
        assert_eq!(OWNER_CHECKS.get() - before, 2);
        assert_eq!(db.successful_write_commits(), commits);
        db.read(|c| {
            let query = c.prepare_cached(&dispatch_page_sql(16))?;
            assert_eq!(query.get_status(StatementStatus::Run), 2);
            assert_eq!(query.get_status(StatementStatus::RePrepare), 0);
            let steps = query.get_status(StatementStatus::VmStep);
            assert!(
                steps < 2 * 1200,
                "{steps} steps for two pages of sixteen indexed pairs"
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(
            f.book.custody_dispatch_status(file, &event.author).unwrap(),
            (true, Some(entry.event_id))
        );
        assert_eq!(
            f.book
                .custody_dispatch_status(missing, &event.author)
                .unwrap(),
            (false, None)
        );
        assert!(f.book.has_manifest_event(file, entry.event_id).unwrap());
        assert!(!f.book.has_manifest_event(file, unknown).unwrap());
        assert!(
            f.book
                .attachment_custody_settled(file, entry.event_id, &recipient, None)
                .unwrap()
        );
        let before = OWNER_CHECKS.get();
        let commits = db.successful_write_commits();
        assert_eq!(
            f.book
                .settle_attachment_custody(file, unknown, &recipient, None)
                .unwrap(),
            CustodySettlement::MissingOffer
        );
        assert_eq!(OWNER_CHECKS.get() - before, 1);
        assert_eq!(db.successful_write_commits(), commits);
        assert_eq!(
            f.book
                .manifest_for_offer(file, Some(entry.event_id))
                .unwrap()
                .as_ref(),
            Some(manifest)
        );
        assert!(
            f.book
                .manifest_for_offer(file, Some(unknown))
                .unwrap()
                .is_none()
        );
        db.read(|c| {
            for sql in [
                CARD_CUSTODY_SQL,
                DISPATCH_STATE_SQL,
                MANIFEST_ORDINAL_SQL,
                MANIFEST_BODY_SQL,
            ] {
                let query = c.prepare_cached(sql)?;
                assert_eq!(query.get_status(StatementStatus::Run), 2, "{sql}");
                // An account-wide index walk can still report zero full scans.
                let steps = query.get_status(StatementStatus::VmStep);
                assert!(steps < 400, "{steps} steps for a hit and a miss: {sql}");
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn group_custody_dispatch_full_binding_cascades_and_rejects_missing_offer() {
        let f = Fixture::new();
        let (entry, original, manifest) = f.fixture(72);
        f.book
            .profile
            .database()
            .transaction(|c| Fixture::install(c, &entry, &original))
            .unwrap();
        let file = manifest.file_conv();
        let recipient = DeviceIdentity::generate().public();
        assert_eq!(
            f.book
                .settle_attachment_custody(file, entry.event_id, &recipient, None)
                .unwrap(),
            CustodySettlement::Changed
        );
        let mut other = recipient.clone();
        other.x25519_pub[0] ^= 1;
        assert!(
            !f.book
                .attachment_custody_settled(file, entry.event_id, &other, None)
                .unwrap()
        );
        other = recipient.clone();
        other.ed25519_pub[0] ^= 1;
        assert!(
            !f.book
                .attachment_custody_settled(file, entry.event_id, &other, None)
                .unwrap()
        );
        assert!(
            !f.book
                .attachment_custody_settled(
                    ConversationId::new([90; 32]),
                    entry.event_id,
                    &recipient,
                    None
                )
                .unwrap()
        );
        assert!(
            !f.book
                .attachment_custody_settled(file, EventId::new([91; 32]), &recipient, None)
                .unwrap()
        );
        f.book
            .profile
            .database()
            .transaction(|c| {
                c.execute(
                    "DELETE FROM file_book_offers WHERE account=?1",
                    [f.book.account.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(
            !f.book
                .attachment_custody_settled(file, entry.event_id, &recipient, None)
                .unwrap()
        );
        assert_eq!(
            f.book
                .settle_attachment_custody(file, entry.event_id, &recipient, None)
                .unwrap(),
            CustodySettlement::MissingOffer
        );
        assert_eq!(
            f.book
                .profile
                .database()
                .read(|c| Ok(c.query_row(
                    "SELECT count(*) FROM file_book_custody_dispatch",
                    [],
                    |r| r.get::<_, i64>(0)
                )?))
                .unwrap(),
            0
        );
    }

    #[test]
    fn group_custody_dispatch_failed_write_retries_without_publishing_acceptance() {
        let f = Fixture::new();
        let (entry, original, manifest) = f.fixture(73);
        f.book
            .profile
            .database()
            .transaction(|c| Fixture::install(c, &entry, &original))
            .unwrap();
        let file = manifest.file_conv();
        let recipient = DeviceIdentity::generate().public();
        f.book.profile.database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER fail_custody_dispatch BEFORE INSERT ON file_book_custody_dispatch BEGIN SELECT RAISE(ABORT,'injected'); END;")?;
            Ok(())
        }).unwrap();
        assert!(
            f.book
                .settle_attachment_custody(file, entry.event_id, &recipient, None)
                .is_err()
        );
        assert!(
            !f.book
                .attachment_custody_settled(file, entry.event_id, &recipient, None)
                .unwrap()
        );
        f.book
            .profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_custody_dispatch")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            f.book
                .settle_attachment_custody(file, entry.event_id, &recipient, None)
                .unwrap(),
            CustodySettlement::Changed
        );
        let demand = Some(EventId::new([99; 32]));
        f.book.profile.database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER fail_custody_update BEFORE UPDATE ON file_book_custody_dispatch BEGIN SELECT RAISE(ABORT,'injected'); END;")?;
            Ok(())
        }).unwrap();
        assert!(
            f.book
                .settle_attachment_custody(file, entry.event_id, &recipient, demand)
                .is_err()
        );
        assert!(
            f.book
                .attachment_custody_settled(file, entry.event_id, &recipient, None)
                .unwrap()
        );
        assert!(
            !f.book
                .attachment_custody_settled(file, entry.event_id, &recipient, demand)
                .unwrap()
        );
        f.book
            .profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_custody_update")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            f.book
                .settle_attachment_custody(file, entry.event_id, &recipient, demand)
                .unwrap(),
            CustodySettlement::Changed
        );
    }

    #[test]
    fn group_custody_dispatch_account_epoch_and_read_faults_are_not_success() {
        use crate::storage::profile::participant;
        let f = Fixture::new();
        let (entry, original, manifest) = f.fixture(74);
        f.book
            .profile
            .database()
            .transaction(|c| Fixture::install(c, &entry, &original))
            .unwrap();
        let file = manifest.file_conv();
        let recipient = DeviceIdentity::generate().public();
        f.book
            .settle_attachment_custody(file, entry.event_id, &recipient, None)
            .unwrap();
        let next = Account::generate();
        participant::prepare_adoption(
            f.book.profile.database(),
            &f.account.public(),
            &next.public(),
        )
        .unwrap();
        participant::finish_adoption(f.book.profile.database(), &next.public()).unwrap();
        assert!(matches!(
            f.book
                .attachment_custody_settled(file, entry.event_id, &recipient, None),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            f.book
                .settle_attachment_custody(file, entry.event_id, &recipient, None),
            Err(LogError::StaleCursor)
        ));
        let check = super::super::DispatchCheck {
            file,
            manifest: entry.event_id,
            recipient: &recipient,
            demand: None,
        };
        assert!(matches!(
            f.book.attachment_custody_page(&[check; 2]),
            Err(LogError::StaleCursor)
        ));
        let other = IndexedFileBook::open(f.book.profile.clone()).unwrap();
        assert!(
            !other
                .attachment_custody_settled(file, entry.event_id, &recipient, None)
                .unwrap()
        );
        assert_eq!(
            other
                .settle_attachment_custody(file, entry.event_id, &recipient, None)
                .unwrap(),
            CustodySettlement::MissingOffer
        );
        participant::prepare_adoption(
            f.book.profile.database(),
            &next.public(),
            &f.account.public(),
        )
        .unwrap();
        participant::finish_adoption(f.book.profile.database(), &f.account.public()).unwrap();
        assert!(matches!(
            f.book
                .attachment_custody_settled(file, entry.event_id, &recipient, None),
            Err(LogError::StaleCursor)
        ));
        let resumed = IndexedFileBook::open(f.book.profile.clone()).unwrap();
        assert!(
            resumed
                .attachment_custody_settled(file, entry.event_id, &recipient, None)
                .unwrap()
        );
        f.book
            .profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TABLE file_book_custody_dispatch")?;
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            resumed.attachment_custody_settled(file, entry.event_id, &recipient, None),
            Err(LogError::Database(_))
        ));
        assert!(matches!(
            resumed.settle_attachment_custody(file, entry.event_id, &recipient, None),
            Err(LogError::Database(_))
        ));
        let upgraded = IndexedFileBook::open(f.book.profile.clone()).unwrap();
        assert!(
            !upgraded
                .attachment_custody_settled(file, entry.event_id, &recipient, None)
                .unwrap()
        );
    }

    #[test]
    fn file_retention_current_order_survives_upgrade_and_rolls_back_erasure() {
        let f = Fixture::new();
        let (first, original, manifest) = f.fixture(71);
        let alias = Event::new(
            &f.device,
            original.conversation_id,
            2,
            vec![],
            2,
            u64::MAX,
            EventKind::FileManifest,
            vec![99],
        );
        let mut latest = first.clone();
        latest.event_id = alias.id;
        latest.wall_clock = u64::MAX;
        let profile = f.book.profile.clone();
        profile.database().transaction(|c| {
            Fixture::install(c, &first, &original)?;
            Fixture::install(c, &latest, &alias)?;
            c.execute_batch("DROP TRIGGER file_book_retention_added; DROP TRIGGER file_book_retention_removed; DROP TABLE file_book_retention; DROP TABLE file_book_offer_retention;")?;
            Ok(())
        }).unwrap();
        let upgraded = IndexedFileBook::open(profile.clone()).unwrap();
        let page = upgraded.retention_page(None).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(
            (page[0].file, page[0].newest, page[0].chunks),
            (manifest.file_conv(), u64::MAX, 1)
        );
        assert!(
            upgraded
                .retention_page(Some((u64::MAX, manifest.file_conv())))
                .unwrap()
                .is_empty()
        );
        let failed: Result<(), LogError> = profile.database().transaction(|c| {
            c.execute(
                "DELETE FROM transcript_rows WHERE row_key=?1",
                [latest.event_id.as_bytes().as_slice()],
            )?;
            Err(invalid("injected later retirement failure"))
        });
        assert!(failed.is_err());
        assert_eq!(
            upgraded
                .retention_for(manifest.file_conv())
                .unwrap()
                .unwrap()
                .newest,
            u64::MAX
        );
        profile
            .database()
            .transaction(|c| {
                c.execute(
                    "DELETE FROM transcript_rows WHERE row_key=?1",
                    [latest.event_id.as_bytes().as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            upgraded
                .retention_for(manifest.file_conv())
                .unwrap()
                .unwrap()
                .newest,
            42
        );
        // A warm open uses only projected metadata. A corrupt selected body is
        // still rejected by the body owner, rather than decoded during startup.
        profile.database().transaction(|c| {
            c.execute("UPDATE transcript_bodies SET plaintext=zeroblob(length(plaintext)) WHERE ordinal IN (SELECT ordinal FROM transcript_rows WHERE row_key=?1)", [first.event_id.as_bytes().as_slice()])?;
            Ok(())
        }).unwrap();
        let warm = IndexedFileBook::open(profile.clone()).unwrap();
        assert_eq!(warm.retention_page(None).unwrap().len(), 1);
        assert!(warm.manifest(manifest.file_conv()).is_err());
        profile
            .database()
            .transaction(|c| {
                c.execute(
                    "DELETE FROM transcript_rows WHERE row_key=?1",
                    [first.event_id.as_bytes().as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(warm.retention_page(None).unwrap().is_empty());
    }

    #[test]
    fn file_retention_upgrade_rejects_changed_binding_atomically() {
        let f = Fixture::new();
        let (entry, original, _) = f.fixture(72);
        let profile = f.book.profile.clone();
        profile.database().transaction(|c| {
            Fixture::install(c, &entry, &original)?;
            c.execute_batch("DROP TRIGGER file_book_retention_added; DROP TRIGGER file_book_retention_removed; DROP TABLE file_book_retention; DROP TABLE file_book_offer_retention; UPDATE file_book_bindings SET digest=zeroblob(32);")?;
            Ok(())
        }).unwrap();
        assert!(IndexedFileBook::open(profile.clone()).is_err());
        let published: bool = profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='file_book_retention')",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert!(
            !published,
            "failed derived migration must roll back its schema"
        );
        assert!(
            f.records.entry(entry.event_id).unwrap().is_some(),
            "authoritative body survives a failed derived migration"
        );
    }

    #[test]
    fn historical_file_eligibility_survives_adoption_without_current_offer_authority() {
        use crate::storage::profile::participant;
        let f = Fixture::new();
        let (entry, original, manifest) = f.fixture(61);
        let profile = f.book.profile.clone();
        profile
            .database()
            .transaction(|c| Fixture::install(c, &entry, &original))
            .unwrap();
        let accepted = f.book.historical_offers_after(0, 1).unwrap();
        assert_eq!(accepted.len(), 1);
        let ordinal = accepted[0].ordinal;
        assert_eq!(accepted[0].account, f.account.public().ed25519_pub);
        assert_eq!(f.book.historical_revisions().unwrap(), (1, 0));
        let adopted = Account::generate();
        participant::prepare_adoption(profile.database(), &f.account.public(), &adopted.public())
            .unwrap();
        participant::finish_adoption(profile.database(), &adopted.public()).unwrap();
        let current = IndexedFileBook::open(profile.clone()).unwrap();
        assert!(!current.eligible_ordinal(ordinal).unwrap());
        assert!(current.manifest(manifest.file_conv()).unwrap().is_none());
        assert!(current.historical_eligible_ordinal(ordinal).unwrap());
        assert!(matches!(
            f.book.historical_revision(),
            Err(LogError::StaleCursor)
        ));
        let failed: Result<(), LogError> = profile.database().transaction(|c| {
            c.execute("DELETE FROM transcript_rows WHERE ordinal=?1", [ordinal])?;
            Err(invalid("injected file retirement failure"))
        });
        assert!(failed.is_err());
        assert!(current.historical_eligible_ordinal(ordinal).unwrap());
        assert_eq!(current.historical_revisions().unwrap(), (1, 0));
        profile
            .database()
            .transaction(|c| {
                c.execute("DELETE FROM transcript_rows WHERE ordinal=?1", [ordinal])?;
                Ok(())
            })
            .unwrap();
        assert!(!current.historical_eligible_ordinal(ordinal).unwrap());
        assert_eq!(current.historical_revisions().unwrap(), (2, 2));
        assert!(current.historical_offers_after(0, 128).unwrap().is_empty());
    }

    #[test]
    fn historical_file_metadata_upgrade_keeps_existing_offers_as_initial_snapshot() {
        let f = Fixture::new();
        let (entry, original, _) = f.fixture(62);
        let profile = f.book.profile.clone();
        profile.database().transaction(|c|{
            Fixture::install(c, &entry, &original)?;
            c.execute_batch("DROP TRIGGER file_book_history_added; DROP TRIGGER file_book_history_removed; DROP TABLE file_book_offer_revisions; DROP TABLE file_book_history_state;")?;
            Ok(())
        }).unwrap();
        let upgraded = IndexedFileBook::open(profile.clone()).unwrap();
        let ordinal: i64 = profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT ordinal FROM transcript_rows WHERE kind=3 AND row_key=?1",
                    [entry.event_id.as_bytes().as_slice()],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert!(upgraded.historical_eligible_ordinal(ordinal).unwrap());
        assert_eq!(upgraded.historical_revisions().unwrap(), (0, 0));
        assert!(upgraded.historical_offers_after(0, 128).unwrap().is_empty());
        let (next, event, _) = f.fixture(63);
        profile
            .database()
            .transaction(|c| Fixture::install(c, &next, &event))
            .unwrap();
        let page = upgraded.historical_offers_after(0, 1).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].revision, 1);
        assert_ne!(page[0].ordinal, ordinal);
        assert!(upgraded.historical_offers_after(1, 1).unwrap().is_empty());
    }

    #[test]
    fn file_binding_and_processed_evidence_commit_with_body_and_survive_reopen() {
        let f = Fixture::new();
        let (entry, original, manifest) = f.fixture(1);
        let aborted: Result<(), LogError> = f.book.profile.database().transaction(|c| {
            Fixture::install(c, &entry, &original)?;
            Err(LogError::CorruptFile(
                "injected later projection failure".into(),
            ))
        });
        assert!(aborted.is_err());
        assert!(f.records.entry(entry.event_id).unwrap().is_none());
        assert!(!f.book.processed(entry.event_id).unwrap());
        assert!(
            f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &entry, &original))
                .unwrap()
        );
        assert!(
            !f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &entry, &original))
                .unwrap()
        );
        assert_eq!(
            f.book.manifest(manifest.file_conv()).unwrap(),
            Some(manifest.clone())
        );
        assert!(f.book.processed(entry.event_id).unwrap());
        let Fixture {
            root,
            device,
            account,
            book,
            records,
        } = f;
        drop(records);
        drop(book);
        let (book, _records) = Fixture::open(root.path(), &device, &account);
        assert_eq!(book.manifest(manifest.file_conv()).unwrap(), Some(manifest));
        assert!(book.processed(entry.event_id).unwrap());
    }

    #[test]
    fn physical_alias_deletion_revokes_eligibility_but_keeps_exact_processing_evidence() {
        let mut f = Fixture::new();
        let (first, original, manifest) = f.fixture(2);
        let alias = Event::new(
            &f.device,
            original.conversation_id,
            2,
            vec![],
            2,
            42,
            EventKind::FileManifest,
            vec![99],
        );
        let mut second = first.clone();
        second.event_id = alias.id;
        f.book
            .profile
            .database()
            .transaction(|c| {
                Fixture::install(c, &first, &original)?;
                Fixture::install(c, &second, &alias)?;
                Ok(())
            })
            .unwrap();
        assert_eq!(f.book.revision().unwrap(), 2);
        let offers = f
            .book
            .offers_page(Some(manifest.file_conv()), None, None, 128, 1024)
            .unwrap();
        assert_eq!(offers.len(), 2);
        assert!(f.book.eligible_ordinal(offers[0].ordinal).unwrap());
        assert_eq!(
            f.book.files_page(None, 128, 1024).unwrap(),
            vec![manifest.file_conv()]
        );
        f.book
            .profile
            .database()
            .transaction(|c| Fixture::install(c, &first, &original))
            .unwrap();
        assert_eq!(f.book.revision().unwrap(), 2);
        f.records
            .remove_where(|row| row.event_id == first.event_id)
            .unwrap();
        assert_eq!(f.book.revision().unwrap(), 3);
        assert!(!f.book.eligible_ordinal(offers[0].ordinal).unwrap());
        assert_eq!(
            f.book.manifest(manifest.file_conv()).unwrap(),
            Some(manifest.clone())
        );
        f.records
            .remove_where(|row| row.event_id == second.event_id)
            .unwrap();
        assert_eq!(f.book.revision().unwrap(), 4);
        assert!(f.book.manifest(manifest.file_conv()).unwrap().is_none());
        assert!(f.book.files_page(None, 128, 1024).unwrap().is_empty());
        assert!(f.book.processed(first.event_id).unwrap());
        assert!(f.book.processed(second.event_id).unwrap());
    }

    #[test]
    fn durable_suppression_revokes_file_key_before_physical_row_cleanup() {
        let f = Fixture::new();
        let (entry, original, manifest) = f.fixture(5);
        f.book
            .profile
            .database()
            .transaction(|c| {
                Fixture::install(c, &entry, &original)?;
                Ok(())
            })
            .unwrap();
        let ordinal = f.book.offers_page(None, None, None, 1, 144).unwrap()[0].ordinal;
        f.book
            .profile
            .database()
            .transaction(|c| {
                c.execute(
                    "INSERT INTO transcript_suppression VALUES(?1,?2)",
                    params![
                        entry.conversation.as_bytes().as_slice(),
                        entry.event_id.as_bytes().as_slice()
                    ],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(f.records.entry(entry.event_id).unwrap().is_some());
        assert!(f.book.manifest(manifest.file_conv()).unwrap().is_none());
        assert!(!f.book.eligible_ordinal(ordinal).unwrap());
        assert_eq!(f.book.revision().unwrap(), 2);
        assert!(f.book.files_page(None, 1, 32).unwrap().is_empty());
        assert!(f.book.processed(entry.event_id).unwrap());
        assert!(
            !f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &entry, &original))
                .unwrap()
        );
        assert!(f.book.manifest(manifest.file_conv()).unwrap().is_none());
    }

    #[test]
    fn canonical_suppression_revokes_raw_aliases_in_either_arrival_order() {
        for identity_first in [false, true] {
            let f = Fixture::new();
            let (entry, original, manifest) = f.fixture(6);
            let host = ConversationId::new([210; 32]);
            let logical = EventId::new([211; 32]);
            // These are the indexed owner's authenticated identity facts. No
            // identity or transcript body is needed by the deletion projection.
            let bind = |c: &Connection| -> Result<(), LogError> {
                c.execute(
                    "INSERT INTO file_identity_headers VALUES(?1,?2,?3,?4,?5,?6,?7,?7,1)",
                    params![
                        host.as_bytes().as_slice(),
                        logical.as_bytes().as_slice(),
                        [212u8; 32].as_slice(),
                        original.author.ed25519_pub().as_slice(),
                        manifest.file_conv().as_bytes().as_slice(),
                        <[u8; 32]>::from(Sha256::digest(&entry.plaintext)).as_slice(),
                        1u64.to_be_bytes().as_slice()
                    ],
                )?;
                c.execute(
                    "INSERT INTO file_identity_aliases VALUES(?1,?2,?3)",
                    params![
                        entry.event_id.as_bytes().as_slice(),
                        host.as_bytes().as_slice(),
                        logical.as_bytes().as_slice()
                    ],
                )?;
                Ok(())
            };
            f.book
                .profile
                .database()
                .transaction(|c| {
                    Fixture::install(c, &entry, &original)?;
                    if identity_first {
                        bind(c)?;
                    }
                    c.execute(
                        "INSERT INTO transcript_suppression VALUES(?1,?2)",
                        params![host.as_bytes().as_slice(), logical.as_bytes().as_slice()],
                    )?;
                    if !identity_first {
                        bind(c)?;
                    }
                    Ok(())
                })
                .unwrap();
            assert!(f.records.entry(entry.event_id).unwrap().is_some());
            assert!(f.book.manifest(manifest.file_conv()).unwrap().is_none());
            assert_eq!(f.book.revision().unwrap(), 2);
            assert!(
                !f.book
                    .profile
                    .database()
                    .transaction(|c| Fixture::install(c, &entry, &original))
                    .unwrap()
            );
        }
    }

    #[test]
    fn offer_pages_seek_past_unrelated_files_without_recompiling() {
        use rusqlite::StatementStatus::{RePrepare, Run, Sort, VmStep};
        let f = Fixture::new();
        let db = f.book.profile.database();
        let rows: Vec<_> = (1..=64).map(|n| f.fixture(n)).collect();
        db.transaction(|c| {
            for (entry, original, _) in &rows {
                Fixture::install(c, entry, original)?;
            }
            Ok(())
        })
        .unwrap();
        db.read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();

        let (entry, event, manifest) = rows.last().unwrap();
        let file = manifest.file_conv();
        let absent = ConversationId::new([99; 32]);
        let other = crate::eventlog::Author::from_ed25519([101; 32]);
        let bodies = MANIFEST_BODY_READS.get();
        assert!(f.book.has_offer(file).unwrap());
        assert!(!f.book.has_offer(absent).unwrap());
        let page = |file, author, after, limit| {
            f.book
                .offers_page(file, author, after, limit, 2 * 144)
                .unwrap()
        };
        let last = page(Some(file), Some(event.author), None, 1);
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].event, entry.event_id);
        assert!(page(Some(file), Some(other), None, 2).is_empty());
        for author in [None, Some(event.author)] {
            let first = page(None, author, None, 1);
            assert_eq!(first[0].event, rows[0].0.event_id);
            let next = page(None, author, Some(first[0].ordinal), 2);
            assert_eq!(
                [next[0].event, next[1].event],
                [rows[1].0.event_id, rows[2].0.event_id]
            );
        }
        assert!(page(None, Some(other), None, 1).is_empty());
        assert_eq!(MANIFEST_BODY_READS.get(), bodies);
        db.read(|c| {
            for (sql, runs) in [
                (FILE_OFFERS_SQL, 2),
                (AUTHOR_OFFERS_SQL, 3),
                (ALL_OFFERS_SQL, 2),
            ] {
                let q = c.prepare_cached(sql)?;
                assert_eq!(q.get_status(Run), runs, "{sql}");
                // A primary-key range walk also reports zero full scan steps.
                let steps = q.get_status(VmStep);
                assert!(steps < 200, "{steps} VM steps for {sql}");
                assert_eq!(q.get_status(Sort), 0, "{sql}");
                assert_eq!(q.get_status(RePrepare), 0, "{sql}");
            }
            Ok(())
        })
        .unwrap();
        db.transaction(|c| {
            c.execute(
                "DELETE FROM file_book_offers WHERE account=?1 AND ordinal=?2",
                params![f.book.account.as_slice(), last[0].ordinal],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(!f.book.has_offer(file).unwrap());
        assert!(page(Some(file), Some(event.author), None, 1).is_empty());
    }

    #[test]
    fn consent_offer_scan_reuses_small_author_window_and_observes_changes() {
        let f = Fixture::new();
        let author = crate::eventlog::Author::from_ed25519(f.device.public().ed25519_pub);
        let page = |after| {
            f.book
                .offers_page(None, Some(author), after, 8, 8 * 144)
                .unwrap()
        };
        let add = |n| {
            let (entry, original, _) = f.fixture(n);
            f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &entry, &original))
                .unwrap();
        };
        OFFER_PAGE_QUERIES.with(|count| count.set(0));
        assert!(page(None).is_empty());
        assert!(page(Some(0)).is_empty());
        add(1);
        let one = page(None);
        assert_eq!(one.len(), 1);
        assert!(page(Some(one[0].ordinal)).is_empty());
        assert_eq!(page(None), one);
        assert_eq!(
            OFFER_PAGE_QUERIES.with(|count| count.get()),
            2,
            "repeated unchanged author offer scan"
        );
        let wrap = |after| {
            let guards = crate::storage::database::observations::READ_GUARDS.get();
            let rows = f.book.wrapping_author_offers_page(author, after).unwrap();
            assert_eq!(
                crate::storage::database::observations::READ_GUARDS.get() - guards,
                1
            );
            rows
        };
        assert_eq!(wrap(one[0].ordinal), one);
        assert_eq!(
            OFFER_PAGE_QUERIES.get(),
            2,
            "warm wrap needs no offer SELECT"
        );
        for n in 2..=8 {
            add(n);
        }
        let full = page(None);
        assert_eq!(full.len(), 8);
        assert_eq!(wrap(full[7].ordinal), full);
        add(9);
        add(10);
        let tail = wrap(full[7].ordinal);
        assert_eq!(tail.len(), 2);
        assert_eq!(wrap(tail[1].ordinal), full);
        let first = page(None);
        assert_eq!(first.len(), 8);
        let before = OFFER_PAGE_QUERIES.get();
        for _ in 0..32 {
            assert_eq!(page(None), first);
        }
        assert_eq!(OFFER_PAGE_QUERIES.get(), before);
        let overlap = page(Some(first[1].ordinal));
        assert_eq!(overlap.len(), 8);
        assert_eq!(&overlap[..6], &first[2..]);
        assert_eq!(page(Some(first[7].ordinal)), overlap[6..]);
        assert_eq!(OFFER_PAGE_QUERIES.get(), before + 2);
        f.book
            .profile
            .database()
            .transaction(|c| {
                c.execute("DELETE FROM file_book_offers", [])?;
                Ok(())
            })
            .unwrap();
        assert!(wrap(tail[1].ordinal).is_empty());
        assert!(page(None).is_empty());
    }
    #[test]
    fn exact_offer_manifest_checks_one_owner_before_reading_the_body() {
        use crate::storage::database::observations::READ_GUARDS;
        let f = Fixture::new();
        let db = f.book.profile.database();
        let (entry, original, manifest) = f.fixture(1);
        let (other, second, _) = f.fixture(2);
        db.transaction(|c| {
            Fixture::install(c, &entry, &original)?;
            Fixture::install(c, &other, &second)
        })
        .unwrap();
        db.read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();
        let file = manifest.file_conv();
        let lookup = |id| f.book.manifest_for_offer(file, Some(id));
        let before = READ_GUARDS.get();
        let bodies = MANIFEST_BODY_READS.get();
        assert_eq!(lookup(original.id).unwrap(), Some(manifest));
        let hit = READ_GUARDS.get() - before;
        assert!(lookup(second.id).unwrap().is_none());
        assert_eq!(
            (
                hit,
                READ_GUARDS.get() - before - hit,
                MANIFEST_BODY_READS.get() - bodies
            ),
            (1, 1, 1)
        );
        db.read(|c| {
            use rusqlite::StatementStatus;
            let gate = c.prepare_cached(MANIFEST_ORDINAL_SQL)?;
            let query = c.prepare_cached(MANIFEST_BODY_SQL)?;
            assert_eq!(
                (
                    gate.get_status(StatementStatus::Run),
                    query.get_status(StatementStatus::Run)
                ),
                (0, 2)
            );
            assert_eq!(query.get_status(StatementStatus::RePrepare), 0);
            assert_eq!(query.get_status(StatementStatus::FullscanStep), 0);
            assert_eq!(query.get_status(StatementStatus::Sort), 0);
            Ok(())
        })
        .unwrap();
        db.transaction(|c| {
            c.execute(
                "UPDATE file_book_bindings SET digest=zeroblob(32) WHERE file=?1",
                [file.as_bytes().as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(lookup(original.id), Err(LogError::CorruptFile(_))));
    }

    #[test]
    fn manifest_body_statement_reuses_compilation_and_rechecks_current_binding() {
        use rusqlite::StatementStatus;
        let f = Fixture::new();
        let db = f.book.profile.database();
        for n in 1..=2 {
            let (entry, original, _) = f.fixture(n);
            db.transaction(|c| Fixture::install(c, &entry, &original))
                .unwrap();
        }
        db.read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();
        let bodies = MANIFEST_BODY_READS.get();
        for n in [1, 2, 1, 2] {
            let file = ConversationId::new([n; 32]);
            assert_eq!(f.book.manifest(file).unwrap().unwrap().file_conv(), file);
        }
        assert!(
            f.book
                .manifest(ConversationId::new([3; 32]))
                .unwrap()
                .is_none()
        );
        assert_eq!(MANIFEST_BODY_READS.get() - bodies, 4);
        db.read(|c| {
            let body = c.prepare_cached(MANIFEST_BODY_SQL)?;
            assert_eq!(body.get_status(StatementStatus::Run), 5);
            assert_eq!(body.get_status(StatementStatus::RePrepare), 0);
            assert_eq!(body.get_status(StatementStatus::FullscanStep), 0);
            Ok(())
        })
        .unwrap();
        db.transaction(|c| {
            assert_eq!(
                c.execute(
                    "UPDATE file_book_bindings SET digest=zeroblob(32) WHERE file=?1",
                    [[1u8; 32]]
                )?,
                1
            );
            Ok(())
        })
        .unwrap();
        assert!(matches!(f.book.manifest(ConversationId::new([1; 32])),
            Err(LogError::CorruptFile(message)) if message.contains("disagrees")));
        assert!(
            f.book
                .manifest(ConversationId::new([2; 32]))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn file_metadata_pages_and_warm_open_never_fetch_unselected_manifest_bodies() {
        let f = Fixture::new();
        for n in 1..=140 {
            let (entry, original, _) = f.fixture(n);
            f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &entry, &original))
                .unwrap();
        }
        assert_eq!(f.book.files_page(None, 128, 64).unwrap().len(), 2);
        assert_eq!(
            f.book
                .offers_page(None, None, None, 128, 288)
                .unwrap()
                .len(),
            2
        );
        assert!(matches!(
            f.book.files_page(None, 129, 1024),
            Err(LogError::InvalidPageBudget)
        ));
        assert!(matches!(
            f.book.offers_page(None, None, None, 128, 143),
            Err(LogError::PageBudgetTooSmall { required: 144 })
        ));
        f.book.profile.database().transaction(|c| { c.execute("UPDATE transcript_bodies SET plaintext=zeroblob(?1) WHERE ordinal=(SELECT min(ordinal) FROM transcript_rows WHERE kind=3)",[MAX_BODY as i64+1])?; Ok(()) }).unwrap();
        let reopened = IndexedFileBook::open(f.book.profile.clone()).unwrap();
        assert_eq!(reopened.files_page(None, 128, 64).unwrap().len(), 2);
        let bodies = MANIFEST_BODY_READS.get();
        let file = ConversationId::new([1; 32]);
        reopened
            .profile
            .database()
            .read(|c| {
                let rejected = c.prepare_cached(MANIFEST_BODY_SQL)?.query_row(
                    params![
                        reopened.account.as_slice(),
                        file.as_bytes().as_slice(),
                        MAX_BODY as i64,
                        rusqlite::types::Null
                    ],
                    |row| Ok(matches!(row.get_ref(3)?, rusqlite::types::ValueRef::Null)),
                )?;
                assert!(rejected, "SQLite must withhold the oversized body");
                Ok(())
            })
            .unwrap();
        assert!(
            matches!(reopened.manifest(file), Err(LogError::CorruptFile(error)) if error.contains("allocation charge"))
        );
        assert_eq!(MANIFEST_BODY_READS.get(), bodies);
        assert!(
            reopened
                .manifest(ConversationId::new([140; 32]))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn account_adoption_fences_old_book_without_importing_former_account_offers() {
        let f = Fixture::new();
        let (entry, original, manifest) = f.fixture(3);
        let mut log = crate::eventlog::persist::PersistentEventLog::open_profile(
            f.book.profile.clone(),
            "pw",
        )
        .unwrap();
        log.append_durable(original.clone()).unwrap();
        f.book
            .profile
            .database()
            .transaction(|c| Fixture::install(c, &entry, &original))
            .unwrap();
        let ordinal = f.book.offers_page(None, None, None, 1, 144).unwrap()[0].ordinal;
        assert!(f.book.has_offer(manifest.file_conv()).unwrap());
        let adopted = Account::generate();
        crate::storage::profile::participant::prepare_adoption(
            f.book.profile.database(),
            &f.account.public(),
            &adopted.public(),
        )
        .unwrap();
        crate::storage::profile::participant::finish_adoption(
            f.book.profile.database(),
            &adopted.public(),
        )
        .unwrap();
        assert!(matches!(
            f.book.eligible_ordinal(ordinal),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(f.book.revision(), Err(LogError::StaleCursor)));
        assert!(matches!(
            f.book.has_offer(manifest.file_conv()),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            f.book
                .manifest_for_offer(manifest.file_conv(), Some(original.id)),
            Err(LogError::StaleCursor)
        ));
        let next = IndexedFileBook::open(f.book.profile.clone()).unwrap();
        assert_eq!(next.import_position().unwrap(), None);
        // The connection is shared, but the new owner's cursor check cannot
        // authorize an offer scan through the old file book.
        let shared = next
            .profile
            .database()
            .read(|c| {
                next.check(c)?;
                f.book.consent_page_on(
                    c,
                    &next.profile,
                    next.receive_owner.as_ref().unwrap(),
                    original.author,
                    0,
                )
            })
            .unwrap();
        assert!(shared.is_none());
        assert_eq!(next.revision().unwrap(), 0);
        assert!(!next.has_offer(manifest.file_conv()).unwrap());
        assert!(next.manifest(manifest.file_conv()).unwrap().is_none());
        assert!(!next.processed(entry.event_id).unwrap());
    }

    #[test]
    fn migration_checkpoint_rolls_back_with_file_binding_and_requires_exact_prefix() {
        let f = Fixture::new();
        assert_eq!(f.book.import_position().unwrap(), Some(None));
        let (entry, original, _) = f.fixture(4);
        let aborted: Result<(), LogError> = f.book.profile.database().transaction(|c| {
            Fixture::install(c, &entry, &original)?;
            f.book.advance_import_on(c, None, Some(1))?;
            Err(invalid("later failure"))
        });
        assert!(aborted.is_err());
        assert_eq!(f.book.import_position().unwrap(), Some(None));
        assert!(!f.book.processed(entry.event_id).unwrap());
        f.book
            .profile
            .database()
            .transaction(|c| f.book.advance_import_on(c, None, Some(1)))
            .unwrap();
        assert_eq!(f.book.import_position().unwrap(), Some(Some(1)));
        assert!(matches!(
            f.book
                .profile
                .database()
                .transaction(|c| f.book.advance_import_on(c, None, Some(2))),
            Err(LogError::StaleCursor)
        ));
        f.book
            .profile
            .database()
            .transaction(|c| f.book.advance_import_on(c, Some(1), None))
            .unwrap();
        assert_eq!(f.book.import_position().unwrap(), None);
    }
    #[test]
    fn file_receive_projection_installs_durable_body_binding_and_first_receipt() {
        let mut f = Fixture::new();
        let effects =
            crate::node::reception_effects::ReceptionEffects::open(f.book.profile.clone()).unwrap();
        let after = effects.head().unwrap();
        let (entry, original, manifest) = f.fixture(7);
        let mut metadata = crate::node::reception_effects::ReceptionMetadata::for_incoming(
            &original,
            &entry,
            &f.device.public(),
            &f.account.account_id(),
            1234,
        );
        f.records
            .record_file_with_reception(&entry, Some(&original), Some(&metadata))
            .unwrap();
        assert_eq!(
            f.book.manifest(manifest.file_conv()).unwrap(),
            Some(manifest)
        );
        assert!(f.book.processed(entry.event_id).unwrap());
        let head = effects.head().unwrap();
        assert_ne!(head, after);
        metadata.received_at = 9999;
        f.records
            .record_file_with_reception(&entry, Some(&original), Some(&metadata))
            .unwrap();
        assert_eq!(effects.head().unwrap(), head);
        let page = effects.page(after, head, Default::default(), 1234).unwrap();
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].metadata.received_at, 1234);
        assert_eq!(
            page.rows[0].source.kind,
            crate::node::reception_effects::ReceptionKind::File
        );
    }

    #[test]
    fn receipt_storage_failure_rolls_back_file_body_binding_and_processing_evidence() {
        let mut f = Fixture::new();
        let effects =
            crate::node::reception_effects::ReceptionEffects::open(f.book.profile.clone()).unwrap();
        let after = effects.head().unwrap();
        let (entry, original, manifest) = f.fixture(8);
        let metadata = crate::node::reception_effects::ReceptionMetadata::for_incoming(
            &original,
            &entry,
            &f.device.public(),
            &f.account.account_id(),
            1234,
        );
        f.book.profile.database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER reject_file_reception BEFORE INSERT ON reception_pending BEGIN SELECT RAISE(ABORT,'injected reception write failure'); END;")?;
            Ok(())
        }).unwrap();
        assert!(
            f.records
                .record_file_with_reception(&entry, Some(&original), Some(&metadata))
                .is_err()
        );
        assert!(f.records.entry(entry.event_id).unwrap().is_none());
        assert!(f.book.manifest(manifest.file_conv()).unwrap().is_none());
        assert!(!f.book.processed(entry.event_id).unwrap());
        assert_eq!(effects.head().unwrap(), after);
        assert_eq!(f.book.revision().unwrap(), 0);
        f.book
            .profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER reject_file_reception;")?;
                Ok(())
            })
            .unwrap();
        f.records
            .record_file_with_reception(&entry, Some(&original), Some(&metadata))
            .unwrap();
        assert_eq!(
            f.book.manifest(manifest.file_conv()).unwrap(),
            Some(manifest)
        );
        assert_ne!(effects.head().unwrap(), after);
    }
    #[test]
    fn display_aliases_keep_the_established_file_transfer_binding() {
        let mut f = Fixture::new();
        let (first, original, manifest) = f.fixture(9);
        let AnyManifest::V1(mut renamed) = manifest.clone() else {
            unreachable!()
        };
        renamed.name = "renamed.txt".into();
        renamed.mime = "application/octet-stream".into();
        let second_original = Event::new(
            &f.device,
            original.conversation_id,
            2,
            vec![],
            2,
            42,
            EventKind::FileManifest,
            vec![222],
        );
        let mut second = first.clone();
        second.event_id = second_original.id;
        second.plaintext = renamed.encode();
        assert!(crate::node::files::same_file_transfer(
            &manifest,
            &AnyManifest::V1(renamed.clone())
        ));
        f.book
            .profile
            .database()
            .transaction(|c| {
                Fixture::install(c, &first, &original)?;
                Fixture::install(c, &second, &second_original)?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            f.book.manifest(manifest.file_conv()).unwrap(),
            Some(manifest.clone())
        );
        assert_eq!(
            f.book
                .manifest_for_offer(manifest.file_conv(), Some(second.event_id))
                .unwrap(),
            Some(manifest.clone()),
            "the alias authorizes a lookup but does not replace the canonical body"
        );
        f.records
            .remove_where(|row| row.event_id == first.event_id)
            .unwrap();
        assert!(
            f.book
                .manifest_for_offer(manifest.file_conv(), Some(first.event_id))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            f.book.manifest(manifest.file_conv()).unwrap(),
            Some(AnyManifest::V1(renamed))
        );
    }

    #[test]
    fn retired_account_producers_cannot_install_effects_in_the_adopted_namespace() {
        let mut f = Fixture::new();
        let (entry, original, _) = f.fixture(10);
        let effects =
            crate::node::reception_effects::ReceptionEffects::open(f.book.profile.clone()).unwrap();
        let mut messages = ReceivedStore::from_profile(
            f.book.profile.clone(),
            &f.root.path().join("received.log"),
            "pw",
        )
        .unwrap();
        let metadata = crate::node::reception_effects::ReceptionMetadata::for_incoming(
            &original,
            &entry,
            &f.device.public(),
            &f.account.account_id(),
            1234,
        );
        let adopted = Account::generate();
        crate::storage::profile::participant::prepare_adoption(
            f.book.profile.database(),
            &f.account.public(),
            &adopted.public(),
        )
        .unwrap();
        crate::storage::profile::participant::finish_adoption(
            f.book.profile.database(),
            &adopted.public(),
        )
        .unwrap();
        let next =
            crate::node::reception_effects::ReceptionEffects::open(f.book.profile.clone()).unwrap();
        let next_head = next.head().unwrap();
        assert!(matches!(
            f.records
                .record_file_with_reception(&entry, Some(&original), Some(&metadata)),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            messages.record_durable_with_reception(&entry, &metadata),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(effects.head(), Err(LogError::StaleCursor)));
        assert_eq!(next.head().unwrap(), next_head);
        assert!(f.records.entry(entry.event_id).unwrap().is_none());
        assert!(messages.entry(entry.event_id).unwrap().is_none());
    }
    #[test]
    fn returned_account_producer_rejects_old_file_store_generation() {
        returned_account_producer(true);
    }

    #[test]
    fn returned_account_producer_rejects_old_message_store_generation() {
        returned_account_producer(false);
    }

    fn returned_account_producer(files: bool) {
        use crate::storage::profile::participant;
        let f = Fixture::new();
        let (mut entry, original, _) = f.fixture(27);
        if !files {
            entry.plaintext =
                crate::node::message::MessageBody::new(b"retained message".to_vec(), None).encode();
        }
        let path = f
            .root
            .path()
            .join(if files { "files.log" } else { "received.log" });
        let open = || {
            if files {
                ReceivedStore::file_cards_from_profile(f.book.profile.clone(), &path, "pw")
            } else {
                ReceivedStore::from_profile(f.book.profile.clone(), &path, "pw")
            }
        };
        let mut old = open().unwrap();
        let effects =
            crate::node::reception_effects::ReceptionEffects::open(f.book.profile.clone()).unwrap();
        let before = effects.head().unwrap();
        let metadata = crate::node::reception_effects::ReceptionMetadata::for_incoming(
            &original,
            &entry,
            &f.device.public(),
            &f.account.account_id(),
            1234,
        );
        let other = Account::generate();
        participant::prepare_adoption(
            f.book.profile.database(),
            &f.account.public(),
            &other.public(),
        )
        .unwrap();
        participant::finish_adoption(f.book.profile.database(), &other.public()).unwrap();
        participant::prepare_adoption(
            f.book.profile.database(),
            &other.public(),
            &f.account.public(),
        )
        .unwrap();
        participant::finish_adoption(f.book.profile.database(), &f.account.public()).unwrap();
        assert!(matches!(effects.head(), Err(LogError::StaleCursor)));
        let effects =
            crate::node::reception_effects::ReceptionEffects::open(f.book.profile.clone()).unwrap();
        let write = |store: &mut ReceivedStore| {
            if files {
                store.record_file_with_reception(&entry, Some(&original), Some(&metadata))
            } else {
                store.record_durable_with_reception(&entry, &metadata)
            }
        };
        assert!(
            matches!(write(&mut old), Err(LogError::StaleCursor)),
            "an old producer must not revive after its account returns"
        );
        assert!(old.entry(entry.event_id).unwrap().is_none());
        assert_eq!(
            effects.head().unwrap(),
            before,
            "stale writes must install no reception work"
        );
        let mut fresh = open().unwrap();
        write(&mut fresh).unwrap();
        assert!(fresh.entry(entry.event_id).unwrap().is_some());
        assert_ne!(effects.head().unwrap(), before);
    }

    #[test]
    fn download_demand_page_is_bounded_advances_and_never_writes() {
        let f = Fixture::new();
        for n in 1..=3 {
            let (row, event, _) = f.fixture(n);
            f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &row, &event))
                .unwrap();
        }
        let db = f.book.profile.database();
        let changes = db.read(|c| Ok(c.total_changes())).unwrap();
        let commits = db.successful_write_commits();
        let revision = f.book.revision().unwrap();
        let (rows, next) = f.book.download_demand_page(None, 2).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(next, Some(ConversationId::new([2; 32])));
        let (rows, next) = f.book.download_demand_page(next, 2).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].file_conv(), ConversationId::new([3; 32]));
        assert_eq!(next, None);
        assert!(f.book.download_demand_page(None, 0).is_err());
        assert!(f.book.download_demand_page(None, 65).is_err());
        assert_eq!(db.read(|c| Ok(c.total_changes())).unwrap(), changes);
        assert_eq!(db.successful_write_commits(), commits);
        assert_eq!(f.book.revision().unwrap(), revision);
        // A completed row vanishes from this projection without a separate queue.
        let work = f
            .book
            .claim_downloads()
            .unwrap()
            .into_iter()
            .find(|work| work.file == ConversationId::new([2; 32]))
            .unwrap();
        f.book.finish_download(work).unwrap();
        let (rows, next) = f.book.download_demand_page(None, 2).unwrap();
        assert_eq!(
            rows.iter().map(AnyManifest::file_conv).collect::<Vec<_>>(),
            vec![ConversationId::new([1; 32]), ConversationId::new([3; 32])]
        );
        assert_eq!(next, Some(ConversationId::new([3; 32])));
        assert!(f.book.download_demand_page(next, 2).unwrap().0.is_empty());
    }

    #[test]
    fn download_pages_reuse_prepared_queries_with_fresh_ticket_bounds() {
        use super::super::work::{CLAIM_FILES_SQL, PAGE_TICKETS_SQL, SCAN_FILES_SQL};
        use rusqlite::StatementStatus;
        let f = Fixture::new();
        let db = f.book.profile.database();
        for n in 1..=2 {
            let (row, event, _) = f.fixture(n);
            db.transaction(|c| Fixture::install(c, &row, &event))
                .unwrap();
        }
        db.read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();
        for generation in 1..=4 {
            let turn = f.book.begin_download_turn(generation).unwrap();
            let end = turn.frontier;
            assert_eq!(turn.jobs.len(), 2);
            let (all, _) = f.book.download_ticket_page(0, end).unwrap();
            assert_eq!(all.len(), 2);
            assert!(f.book.download_ticket_page(end, end).unwrap().0.is_empty());
        }
        db.read(|c| {
            for (sql, runs) in [
                (SCAN_FILES_SQL, 4),
                (CLAIM_FILES_SQL, 4),
                (PAGE_TICKETS_SQL, 8),
            ] {
                let query = c.prepare_cached(sql)?;
                assert_eq!(query.get_status(StatementStatus::Run), runs, "{sql}");
                assert_eq!(query.get_status(StatementStatus::RePrepare), 0, "{sql}");
                assert_eq!(query.get_status(StatementStatus::FullscanStep), 0, "{sql}");
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn download_turn_checks_one_owner_and_keeps_the_pre_rotation_frontier() {
        let f = Fixture::new();
        let db = f.book.profile.database();
        let turn = f.book.begin_download_turn(7).unwrap();
        let empty = turn.frontier;
        assert!(turn.jobs.is_empty() && !turn.has_more);
        for count in 0..=9 {
            if count > 0 {
                let (row, event, _) = f.fixture(count);
                db.transaction(|c| Fixture::install(c, &row, &event))
                    .unwrap();
            }
            let expected = empty + i64::from(count);
            let commits = db.successful_write_commits();
            let before = OWNER_CHECKS.get();
            let turns = if count == 9 { 1 } else { 16 };
            for _ in 0..turns {
                let turn = f.book.begin_download_turn(7).unwrap();
                assert_eq!(turn.has_more, count == 9);
                let selected = turn.jobs;
                assert_eq!(turn.frontier, expected);
                assert_eq!(selected.len(), usize::from(count.min(8)));
                assert!(selected.iter().all(|work| work.revision == 1));
            }
            assert_eq!(OWNER_CHECKS.get() - before, turns, "queue length {count}");
            assert_eq!(
                db.successful_write_commits() - commits,
                usize::from(count == 9)
            );
        }
        let turn = f.book.begin_download_turn(7).unwrap();
        assert_eq!(turn.frontier, empty + 9 + 8);
        assert_eq!(turn.jobs[0].file, ConversationId::new([9; 32]));
        assert_eq!(f.records.body_reads(), 0);
    }

    #[test]
    fn download_claim_all_fit_is_read_only() {
        for count in [1, 8] {
            let f = Fixture::new();
            for n in 1..=count {
                let (row, event, _) = f.fixture(n);
                f.book
                    .profile
                    .database()
                    .transaction(|c| Fixture::install(c, &row, &event))
                    .unwrap();
            }
            let database = f.book.profile.database();
            let changes = database.read(|c| Ok(c.total_changes())).unwrap();
            let commits = database.successful_write_commits();
            let revision = f.book.revision().unwrap();
            for _ in 0..8 {
                let selected = f.book.claim_downloads().unwrap();
                assert_eq!(selected.len(), usize::from(count));
                assert_eq!(
                    selected.iter().map(|work| work.file).collect::<Vec<_>>(),
                    (1..=count)
                        .map(|n| ConversationId::new([n; 32]))
                        .collect::<Vec<_>>()
                );
                assert!(selected.iter().all(|work| work.revision == 1));
            }
            assert_eq!(
                database.read(|c| Ok(c.total_changes())).unwrap(),
                changes,
                "all-fit queue of {count} must not rewrite tickets or counters"
            );
            assert_eq!(database.successful_write_commits(), commits);
            assert_eq!(f.book.revision().unwrap(), revision);
            assert_eq!(f.records.body_reads(), 0);
        }
    }

    #[test]
    fn download_claim_new_ninth_gets_a_bounded_fair_turn() {
        let f = Fixture::new();
        for n in 1..=8 {
            let (row, event, _) = f.fixture(n);
            f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &row, &event))
                .unwrap();
        }
        let full = f.book.claim_downloads().unwrap();
        assert_eq!(full.len(), 8);
        for _ in 1..8 {
            assert_eq!(f.book.claim_downloads().unwrap().len(), 8);
        }
        let (row, event, _) = f.fixture(9);
        f.book
            .profile
            .database()
            .transaction(|c| Fixture::install(c, &row, &event))
            .unwrap();
        let database = f.book.profile.database();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        let first = f.book.claim_downloads().unwrap();
        assert_eq!(
            first.capacity(),
            full.capacity(),
            "lookahead must not expand a full download page"
        );
        assert_eq!(
            first.iter().map(|work| work.file).collect::<Vec<_>>(),
            (1..=8)
                .map(|n| ConversationId::new([n; 32]))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap() - changes,
            9,
            "one ticket reservation and eight rotated rows"
        );
        assert_eq!(database.successful_write_commits() - commits, 1);
        let second = f.book.claim_downloads().unwrap();
        assert_eq!(second.len(), 8);
        assert_eq!(second[0].file, ConversationId::new([9; 32]));
        assert_eq!(f.records.body_reads(), 0);
    }

    #[test]
    fn download_priority_snapshot_includes_new_requests_without_rotating_tickets() {
        let f = Fixture::new();
        let (row, event, manifest) = f.fixture(1);
        f.book
            .profile
            .database()
            .transaction(|c| Fixture::install(c, &row, &event))
            .unwrap();
        let before = f.book.claim_downloads().unwrap()[0];
        let frontier = f.book.download_ticket_frontier().unwrap();
        assert!(
            f.book
                .download_ticket_page(frontier, frontier)
                .unwrap()
                .0
                .is_empty()
        );
        f.book.request_download(manifest.file_conv()).unwrap();
        let end = f.book.download_ticket_frontier().unwrap();
        let changes = f.book.profile.database().successful_write_commits();
        let (requested, next) = f.book.download_ticket_page(frontier, end).unwrap();
        assert_eq!(next, end);
        assert_eq!(requested.len(), 1);
        assert_eq!(requested[0].file, before.file);
        assert!(requested[0].revision > before.revision);
        assert_eq!(
            f.book.profile.database().successful_write_commits(),
            changes
        );
        f.book.finish_download(before).unwrap();
        assert_eq!(
            f.book.download_ticket_page(frontier, end).unwrap().0.len(),
            1
        );
    }

    #[test]
    fn download_demand_pages_do_not_skip_tickets_in_a_coalesced_burst() {
        let f = Fixture::new();
        let start = f.book.download_ticket_frontier().unwrap();
        let install = |n| {
            let (row, event, manifest) = f.fixture(n);
            f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &row, &event))
                .unwrap();
            manifest.file_conv()
        };
        let observed: Vec<_> = (1..=9).map(install).collect();
        let end = f.book.download_ticket_frontier().unwrap();
        let next_file = install(10);

        let (first, continuation) = f.book.download_ticket_page(start, end).unwrap();
        let (second, completed) = f.book.download_ticket_page(continuation, end).unwrap();
        assert_eq!(first.len(), 8);
        assert_eq!(completed, end);
        assert_eq!(
            first
                .into_iter()
                .chain(second)
                .map(|job| job.file)
                .collect::<Vec<_>>(),
            observed
        );

        let next_end = f.book.download_ticket_frontier().unwrap();
        let (next, completed) = f.book.download_ticket_page(completed, next_end).unwrap();
        assert_eq!(next[0].file, next_file);
        assert_eq!(completed, next_end);
    }

    #[test]
    fn download_claim_rotation_failure_preserves_queue_and_counter() {
        let f = Fixture::new();
        for n in 1..=9 {
            let (row, event, _) = f.fixture(n);
            f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &row, &event))
                .unwrap();
        }
        let database = f.book.profile.database();
        database.transaction(|c| {
            c.execute_batch("CREATE TEMP TRIGGER fail_download_rotation BEFORE UPDATE OF ticket ON file_download_pending WHEN OLD.ticket=2 AND NEW.ticket<>OLD.ticket BEGIN SELECT RAISE(ABORT,'injected rotation failure'); END")?;
            Ok(())
        }).unwrap();
        let commits = database.successful_write_commits();
        assert!(f.book.claim_downloads().is_err());
        assert!(f.book.begin_download_turn(7).is_err());
        assert_eq!(database.successful_write_commits(), commits);
        database.read(|c| {
            assert!(c.query_row("SELECT policy IS NULL AND done=0 FROM file_download_scan", [], |r| r.get::<_, bool>(0))?);
            assert_eq!(c.query_row("SELECT next_ticket FROM file_download_scan", [], |r| r.get::<_, i64>(0))?, 10);
            assert_eq!(c.query_row("SELECT count(*) FROM file_download_pending WHERE ticket BETWEEN 1 AND 9 AND revision=1", [], |r| r.get::<_, i64>(0))?, 9);
            Ok(())
        }).unwrap();
        database
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_download_rotation")?;
                Ok(())
            })
            .unwrap();
        let turn = f.book.begin_download_turn(7).unwrap();
        assert_eq!(turn.frontier, 19);
        let first = turn.jobs;
        assert_eq!(first.len(), 8);
        assert!(first.iter().all(|work| work.revision == 2));
        assert_eq!(
            f.book.begin_download_turn(7).unwrap().jobs[0].file,
            ConversationId::new([9; 32])
        );
        // The full reservation must fit before any row can move.
        let last = i64::MAX - 5;
        database
            .transaction(|c| {
                c.execute("UPDATE file_download_scan SET next_ticket=?1", [last])?;
                Ok(())
            })
            .unwrap();
        assert!(f.book.begin_download_turn(7).is_err());
        assert_eq!(f.book.download_ticket_frontier().unwrap(), last);
    }

    #[test]
    fn durable_download_work_is_bounded_fair_and_survives_reopen() {
        let f = Fixture::new();
        for n in 1..=130 {
            let (row, event, _) = f.fixture(n);
            f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &row, &event))
                .unwrap();
        }
        let db = f.book.profile.database();
        let before = db.read(|c| Ok(c.total_changes())).unwrap();
        f.book.discover_downloads(7).unwrap();
        let first_page = db.read(|c| Ok(c.total_changes())).unwrap();
        assert_eq!(
            first_page - before,
            128 + 3,
            "one reservation, policy and scan cursor"
        );
        f.book.discover_downloads(7).unwrap();
        assert_eq!(
            db.read(|c| Ok(c.total_changes())).unwrap() - first_page,
            2 + 2
        );
        let state = f.book.download_schedule().unwrap();
        assert!(
            state.pending && !state.preparing,
            "queued work alone must back off"
        );
        let first = f.book.claim_downloads().unwrap();
        assert_eq!(first.len(), 8);
        let Fixture {
            root,
            device,
            account,
            book,
            records,
        } = f;
        drop(records);
        drop(book);
        let (book, records) = Fixture::open(root.path(), &device, &account);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..17 {
            let page = book.claim_downloads().unwrap();
            assert!(page.len() <= 8);
            for work in page {
                seen.insert(work.file);
                book.finish_download(work).unwrap();
            }
        }
        assert_eq!(seen.len(), 130);
        assert!(!book.download_schedule().unwrap().pending);
        assert_eq!(
            records.body_reads(),
            0,
            "download discovery and retries are metadata only"
        );
        book.discover_downloads(8).unwrap();
        assert_eq!(
            book.claim_downloads().unwrap().len(),
            8,
            "changed consent rechecks retained offers"
        );
    }
    #[test]
    fn download_failure_rolls_back_body_and_stale_ack_preserves_new_offer() {
        let f = Fixture::new();
        let (first, original, manifest) = f.fixture(1);
        f.book.profile.database().transaction(|c| {c.execute_batch("CREATE TRIGGER fail_download BEFORE INSERT ON file_download_pending BEGIN SELECT RAISE(ABORT,'injected download scheduling failure'); END")?;Ok(())}).unwrap();
        assert!(
            f.book
                .profile
                .database()
                .transaction(|c| Fixture::install(c, &first, &original))
                .is_err()
        );
        assert!(!f.book.processed(first.event_id).unwrap());
        assert!(f.records.entry(first.event_id).unwrap().is_none());
        f.book
            .profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_download")?;
                Fixture::install(c, &first, &original)
            })
            .unwrap();
        let work = f.book.claim_downloads().unwrap()[0];
        let alias = Event::new(
            &f.device,
            original.conversation_id,
            2,
            vec![],
            2,
            42,
            EventKind::FileManifest,
            vec![9],
        );
        let mut second = first.clone();
        second.event_id = alias.id;
        f.book
            .profile
            .database()
            .transaction(|c| Fixture::install(c, &second, &alias))
            .unwrap();
        f.book.finish_download(work).unwrap();
        assert!(
            f.book.pending_for_test(manifest.file_conv()),
            "new durable offer cannot lose its only scheduling fact to an old completion"
        );
        let current = f.book.claim_downloads().unwrap()[0];
        assert!(current.revision > work.revision);
        f.book.finish_download(current).unwrap();
        assert!(!f.book.pending_for_test(manifest.file_conv()));
    }

    #[test]
    fn completed_download_scan_rejects_stale_owner_and_storage_failure() {
        use crate::storage::profile::participant;
        let f = Fixture::new();
        f.book.discover_downloads(7).unwrap();
        let next = Account::generate();
        participant::prepare_adoption(
            f.book.profile.database(),
            &f.account.public(),
            &next.public(),
        )
        .unwrap();
        participant::finish_adoption(f.book.profile.database(), &next.public()).unwrap();
        assert!(matches!(
            f.book.begin_download_turn(7),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            f.book.claim_downloads(),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            f.book.discover_downloads(7),
            Err(LogError::StaleCursor)
        ));
        participant::prepare_adoption(
            f.book.profile.database(),
            &next.public(),
            &f.account.public(),
        )
        .unwrap();
        participant::finish_adoption(f.book.profile.database(), &f.account.public()).unwrap();
        assert!(matches!(
            f.book.claim_downloads(),
            Err(LogError::StaleCursor)
        ));
        assert!(
            matches!(f.book.discover_downloads(7), Err(LogError::StaleCursor)),
            "returning to an account must not revive its retired scan owner"
        );
        let fresh = Fixture::new();
        fresh.book.discover_downloads(7).unwrap();
        fresh
            .book
            .profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TABLE file_download_scan")?;
                Ok(())
            })
            .unwrap();
        assert!(
            fresh.book.discover_downloads(7).is_err(),
            "quiet scans must propagate storage read failures"
        );
        assert!(fresh.book.begin_download_turn(7).is_err());
    }

    #[test]
    fn completed_download_scan_is_quiet_and_changed_policy_resumes() {
        let f = Fixture::new();
        f.book.discover_downloads(7).unwrap();
        let database = f.book.profile.database();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        for _ in 0..8 {
            f.book.discover_downloads(7).unwrap();
        }
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap(),
            changes,
            "completed unchanged policy scans must perform no writes"
        );
        assert_eq!(database.successful_write_commits(), commits);
        let (row, event, _) = f.fixture(1);
        database
            .transaction(|c| Fixture::install(c, &row, &event))
            .unwrap();
        assert_eq!(
            f.book.claim_downloads().unwrap().len(),
            1,
            "a new offer must enqueue after the scan has completed"
        );
        for work in f.book.claim_downloads().unwrap() {
            f.book.finish_download(work).unwrap();
        }
        f.book.discover_downloads(8).unwrap();
        assert_eq!(
            f.book.claim_downloads().unwrap().len(),
            1,
            "a changed policy must rediscover retained offers"
        );
    }

    #[test]
    fn file_receive_empty_candidate_turns_do_not_commit_or_rewrite_scan() {
        let f = Fixture::new();
        let conversation = ConversationId::new([12; 32]);
        let database = f.book.profile.database();
        let before_changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let before_commits = database.successful_write_commits();
        for _ in 0..8 {
            assert!(f.book.receive_conversations().unwrap().is_empty());
            assert_eq!(f.book.receive_order.lock().unwrap().capacity(), 0);
            assert!(
                f.book
                    .receive_candidates(conversation, 8, 8 * 1024 * 1024)
                    .unwrap()
                    .is_empty()
            );
        }
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap(),
            before_changes,
            "empty receive turns must not rewrite the unchanged scan cursor"
        );
        assert_eq!(
            database.successful_write_commits(),
            before_commits,
            "empty receive turns must not create durable write transactions"
        );
        assert_eq!(f.records.body_reads(), 0);
    }

    #[test]
    fn file_receive_idle_tail_preserves_order_without_durable_rewrites() {
        use crate::eventlog::{Author, persist::PersistentEventLog};
        let f = Fixture::new();
        let mut log = PersistentEventLog::open_profile(f.book.profile.clone(), "pw").unwrap();
        let sender = DeviceIdentity::generate();
        let own = Author::from_ed25519(f.device.public().ed25519_pub);
        let conversation = ConversationId::new([12; 32]);
        let other = ConversationId::new([13; 32]);
        for sequence in 1..=3 {
            log.append_durable(Event::new(
                &sender,
                conversation,
                sequence,
                vec![],
                sequence,
                0,
                EventKind::FileManifest,
                vec![1; 100],
            ))
            .unwrap();
        }
        let rows = log
            .repository()
            .unwrap()
            .committed_headers_page(None, 128)
            .unwrap();
        f.book.discover_receives(None, &rows, own).unwrap();
        for (rows, bytes) in [(0, 4096), (129, 4096), (1, 0), (1, 8 * 1024 * 1024 + 1)] {
            assert!(matches!(
                f.book.receive_candidates(other, rows, bytes),
                Err(crate::eventlog::LogError::InvalidPageBudget)
            ));
        }
        assert!(
            f.book
                .receive_candidates(other, 8, 4096)
                .unwrap()
                .is_empty()
        );
        assert!(
            f.book.receive_order.lock().unwrap().is_empty(),
            "an idle conversation must not load another conversation's pending offers"
        );
        let expected: Vec<_> = rows.iter().map(|row| row.header.id).collect();
        let database = f.book.profile.database();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        for _ in 0..8 {
            assert_eq!(
                f.book.receive_candidates(conversation, 8, 4096).unwrap(),
                expected
            );
            assert_eq!(
                f.book.receive_order.lock().unwrap().capacity(),
                expected.len()
            );
        }
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap(),
            changes,
            "retrying an unchanged global tail must not rewrite its tickets"
        );
        assert_eq!(database.successful_write_commits(), commits);
        assert_eq!(f.records.body_reads(), 0);

        // Newly enqueued work must take its fair turn ahead of the old retry.
        log.append_durable(Event::new(
            &sender,
            other,
            1,
            vec![],
            4,
            0,
            EventKind::FileManifest,
            vec![2; 100],
        ))
        .unwrap();
        let after = f.book.receive_after().unwrap();
        let added = log
            .repository()
            .unwrap()
            .committed_headers_page(after, 128)
            .unwrap();
        f.book.discover_receives(after, &added, own).unwrap();
        assert_eq!(
            f.book.receive_candidates(conversation, 8, 4096).unwrap(),
            expected
        );
        assert_eq!(
            f.book.receive_conversations().unwrap().first(),
            Some(&other)
        );
        for id in &expected {
            f.book.mark_processed(*id).unwrap();
        }
        assert!(
            f.book
                .receive_candidates(conversation, 8, 4096)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn file_receive_interleaved_tail_retains_cross_conversation_fairness() {
        use crate::eventlog::{Author, persist::PersistentEventLog};
        let f = Fixture::new();
        let mut log = PersistentEventLog::open_profile(f.book.profile.clone(), "pw").unwrap();
        let sender = DeviceIdentity::generate();
        let own = Author::from_ed25519(f.device.public().ed25519_pub);
        let conversation = ConversationId::new([12; 32]);
        let other = ConversationId::new([13; 32]);
        for sequence in 1..=3 {
            log.append_durable(Event::new(
                &sender,
                if sequence == 2 { other } else { conversation },
                sequence,
                vec![],
                sequence,
                0,
                EventKind::FileManifest,
                vec![1; 100],
            ))
            .unwrap();
        }
        let rows = log
            .repository()
            .unwrap()
            .committed_headers_page(None, 128)
            .unwrap();
        f.book.discover_receives(None, &rows, own).unwrap();
        assert_eq!(
            f.book
                .receive_candidates(conversation, 8, 4096)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            f.book.receive_conversations().unwrap().first(),
            Some(&other),
            "matching the last ticket cannot hide an interleaved conversation"
        );

        // Inject a read error for the other conversation's legacy completion.
        // SQLite rejects abs(i64::MIN) when the view actually visits that row.
        let db = f.book.profile.database();
        db.transaction(|c| {
            c.execute(
                "INSERT INTO file_book_processed VALUES(?1,?2)",
                params![
                    f.book.account.as_slice(),
                    rows[1].header.id.as_bytes().as_slice()
                ],
            )?;
            c.execute_batch(
                "CREATE TEMP VIEW file_book_processed AS
                 SELECT account,event FROM main.file_book_processed
                 WHERE abs(CASE WHEN length(event)=32 THEN -9223372036854775808 ELSE 0 END)",
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            f.book.receive_conversations().unwrap().first(),
            Some(&other)
        );
        assert_eq!(
            f.book
                .receive_candidates(conversation, 8, 4096)
                .unwrap()
                .len(),
            2
        );
        let before = f.book.receive_order.lock().unwrap().clone();
        assert!(f.book.receive_candidates(other, 8, 4096).is_err());
        assert_eq!(*f.book.receive_order.lock().unwrap(), before);
        db.transaction(|c| {
            c.execute_batch("DROP VIEW temp.file_book_processed")?;
            Ok(())
        })
        .unwrap();
        assert!(
            f.book
                .receive_candidates(other, 8, 4096)
                .unwrap()
                .is_empty()
        );
        assert_eq!(f.book.receive_conversations().unwrap(), vec![conversation]);
    }

    #[test]
    fn file_receive_small_blocked_rotation_is_read_only_and_fair() {
        use crate::eventlog::{Author, persist::PersistentEventLog};
        let f = Fixture::new();
        let mut log = PersistentEventLog::open_profile(f.book.profile.clone(), "pw").unwrap();
        let sender = DeviceIdentity::generate();
        let own = Author::from_ed25519(f.device.public().ed25519_pub);
        let conversations: Vec<_> = (10..22).map(|n| ConversationId::new([n; 32])).collect();
        for (index, conversation) in conversations.iter().enumerate() {
            log.append_durable(Event::new(
                &sender,
                *conversation,
                index as u64 + 1,
                vec![],
                index as u64 + 1,
                0,
                EventKind::FileManifest,
                vec![1; 100],
            ))
            .unwrap();
        }
        let rows = log
            .repository()
            .unwrap()
            .committed_headers_page(None, 128)
            .unwrap();
        f.book.discover_receives(None, &rows, own).unwrap();
        let database = f.book.profile.database();
        let before = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..8 {
            // Clones share the runtime scheduling owner.
            let clone = f.book.clone();
            for conversation in clone.receive_conversations().unwrap() {
                let ids = clone.receive_candidates(conversation, 8, 4096).unwrap();
                assert_eq!(ids.len(), 1);
                seen.insert(conversation);
            }
        }
        assert_eq!(
            seen.len(),
            conversations.len(),
            "blocked work must not starve a later conversation"
        );
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap(),
            before,
            "fair retry ordering is runtime state, not durable progress"
        );
        assert_eq!(database.successful_write_commits(), commits);
        assert_eq!(f.records.body_reads(), 0);
    }

    #[test]
    fn file_receive_runtime_order_is_not_published_after_failed_cleanup() {
        use crate::eventlog::{Author, persist::PersistentEventLog};
        let f = Fixture::new();
        let mut log = PersistentEventLog::open_profile(f.book.profile.clone(), "pw").unwrap();
        let sender = DeviceIdentity::generate();
        let conversation = ConversationId::new([12; 32]);
        for sequence in 1..=2 {
            log.append_durable(Event::new(
                &sender,
                conversation,
                sequence,
                vec![],
                sequence,
                0,
                EventKind::FileManifest,
                vec![1; 100],
            ))
            .unwrap();
        }
        let rows = log
            .repository()
            .unwrap()
            .committed_headers_page(None, 128)
            .unwrap();
        f.book
            .discover_receives(
                None,
                &rows,
                Author::from_ed25519(f.device.public().ed25519_pub),
            )
            .unwrap();
        assert_eq!(
            f.book.receive_candidates(conversation, 1, 4096).unwrap(),
            vec![rows[0].header.id]
        );
        let before = f.book.receive_order.lock().unwrap().clone();
        f.book.profile.database().transaction(|c| {
            // Model a retained legacy completion whose pending cleanup failed.
            c.execute("INSERT INTO file_book_processed VALUES(?1,?2)", params![f.book.account.as_slice(), rows[1].header.id.as_bytes().as_slice()])?;
            c.execute_batch("CREATE TRIGGER fail_receive_retirement BEFORE DELETE ON file_receive_pending BEGIN SELECT RAISE(ABORT,'injected'); END;")?;
            Ok(())
        }).unwrap();
        assert!(f.book.receive_candidates(conversation, 1, 4096).is_err());
        assert_eq!(*f.book.receive_order.lock().unwrap(), before);
        f.book
            .profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_receive_retirement")?;
                Ok(())
            })
            .unwrap();
        assert!(
            f.book
                .receive_candidates(conversation, 1, 4096)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            f.book.receive_candidates(conversation, 1, 4096).unwrap(),
            vec![rows[0].header.id]
        );
        assert!(f.book.receive_order.lock().unwrap().capacity() <= 128);
    }

    #[test]
    fn file_receive_runtime_rotation_falls_back_above_its_bound() {
        use crate::eventlog::{Author, persist::PersistentEventLog};
        let f = Fixture::new();
        let mut log = PersistentEventLog::open_profile(f.book.profile.clone(), "pw").unwrap();
        let sender = DeviceIdentity::generate();
        let own = Author::from_ed25519(f.device.public().ed25519_pub);
        let conversation = ConversationId::new([12; 32]);
        for sequence in 1..=129 {
            log.append_durable(Event::new(
                &sender,
                conversation,
                sequence,
                vec![],
                sequence,
                0,
                EventKind::FileManifest,
                vec![1; 100],
            ))
            .unwrap();
        }
        let first = log
            .repository()
            .unwrap()
            .committed_headers_page(None, 128)
            .unwrap();
        f.book.discover_receives(None, &first, own).unwrap();
        // A second reader acquired the same page before the first committed.
        f.book.discover_receives(None, &first, own).unwrap();
        f.book.discover_receives(None, &[], own).unwrap();
        let after = f.book.receive_after().unwrap();
        let last = log
            .repository()
            .unwrap()
            .committed_headers_page(after, 128)
            .unwrap();
        f.book.discover_receives(after, &last, own).unwrap();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..18 {
            seen.extend(
                f.book
                    .receive_candidates(conversation, 8, 8 * 1024 * 1024)
                    .unwrap(),
            );
        }
        assert_eq!(seen.len(), 129, "large queues retain indexed fair rotation");
        f.book.forget_receive(last[0].header.id).unwrap();
        let database = f.book.profile.database();
        let before = database.read(|c| Ok(c.total_changes())).unwrap();
        seen.clear();
        for _ in 0..32 {
            seen.extend(
                f.book
                    .receive_candidates(conversation, 8, 8 * 1024 * 1024)
                    .unwrap(),
            );
        }
        assert_eq!(
            seen.len(),
            128,
            "shrinking through the bound retains every pending row"
        );
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap(),
            before,
            "the bounded runtime path must resume after shrink"
        );
    }

    #[test]
    fn file_receive_empty_candidate_turns_reject_stale_owner_and_read_failure() {
        use crate::storage::profile::participant;
        let f = Fixture::new();
        let conversation = ConversationId::new([12; 32]);
        assert!(
            f.book
                .receive_candidates(conversation, 8, 4096)
                .unwrap()
                .is_empty()
        );
        let next = Account::generate();
        participant::prepare_adoption(
            f.book.profile.database(),
            &f.account.public(),
            &next.public(),
        )
        .unwrap();
        participant::finish_adoption(f.book.profile.database(), &next.public()).unwrap();
        assert!(matches!(
            f.book.receive_candidates(conversation, 8, 4096),
            Err(LogError::StaleCursor)
        ));
        participant::prepare_adoption(
            f.book.profile.database(),
            &next.public(),
            &f.account.public(),
        )
        .unwrap();
        participant::finish_adoption(f.book.profile.database(), &f.account.public()).unwrap();
        assert!(
            matches!(
                f.book.receive_candidates(conversation, 8, 4096),
                Err(LogError::StaleCursor)
            ),
            "returning to the same account must not revive its old receive owner"
        );
        let fresh = Fixture::new();
        fresh
            .book
            .profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TABLE file_receive_pending")?;
                Ok(())
            })
            .unwrap();
        assert!(
            matches!(
                fresh.book.receive_candidates(conversation, 8, 4096),
                Err(LogError::Database(_))
            ),
            "a failed receive query must not become a successful empty page"
        );
    }

    #[test]
    fn file_receive_discovery_is_atomic_fair_and_does_not_discard_large_legal_rows() {
        use crate::eventlog::{Author, persist::PersistentEventLog};
        let f = Fixture::new();
        let mut log = PersistentEventLog::open_profile(f.book.profile.clone(), "pw").unwrap();
        let sender = DeviceIdentity::generate();
        let own = Author::from_ed25519(f.device.public().ed25519_pub);
        let conversation = ConversationId::new([12; 32]);
        for sequence in 1..=40 {
            let event = Event::new(
                &sender,
                conversation,
                sequence,
                vec![],
                sequence,
                0,
                EventKind::FileManifest,
                vec![1; if sequence == 1 { 512 * 1024 } else { 100 }],
            );
            log.append_durable(event).unwrap();
        }
        let rows = log
            .repository()
            .unwrap()
            .committed_headers_page(None, 128)
            .unwrap();
        f.book.profile.database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER fail_file_discovery BEFORE INSERT ON file_receive_pending WHEN NEW.ticket=20 BEGIN SELECT RAISE(ABORT,'injected'); END;")?;Ok(())
        }).unwrap();
        assert!(f.book.discover_receives(None, &rows, own).is_err());
        assert_eq!(f.book.receive_after().unwrap(), None);
        assert!(
            f.book
                .receive_candidates(conversation, 8, 4096)
                .unwrap()
                .is_empty()
        );
        f.book
            .profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_file_discovery")?;
                Ok(())
            })
            .unwrap();
        f.book.discover_receives(None, &rows, own).unwrap();
        let first = f.book.receive_candidates(conversation, 8, 4096).unwrap();
        assert!(!first.contains(&rows[0].header.id));
        for id in &first {
            f.book.mark_processed(*id).unwrap();
        }
        let reopened = IndexedFileBook::open(f.book.profile.clone()).unwrap();
        assert_eq!(
            reopened.receive_after().unwrap(),
            rows.last().map(|row| row.ordinal)
        );
        let mut seen = std::collections::HashSet::new();
        for _ in 0..6 {
            seen.extend(
                reopened
                    .receive_candidates(conversation, 8, 8 * 1024 * 1024)
                    .unwrap(),
            );
        }
        assert!(
            seen.contains(&rows[0].header.id),
            "small budgets must not retire a valid large row"
        );
        assert_eq!(seen.len(), 40 - first.len());
        assert!(first.iter().all(|id| !seen.contains(id)));
        assert_eq!(f.records.body_reads(), 0);
    }

    #[test]
    fn file_receive_undiscovered_headers_keep_bounded_worker_scheduled() {
        use crate::eventlog::{Author, persist::PersistentEventLog};
        let f = Fixture::new();
        let mut log = PersistentEventLog::open_profile(f.book.profile.clone(), "pw").unwrap();
        f.book.discover_downloads(0).unwrap();
        assert!(!f.book.download_schedule().unwrap().pending);
        let sender = DeviceIdentity::generate();
        let conversation = ConversationId::new([23; 32]);
        for sequence in 1..=129 {
            log.append_durable(Event::new(
                &sender,
                conversation,
                sequence,
                vec![],
                sequence,
                0,
                EventKind::Message,
                vec![1],
            ))
            .unwrap();
        }
        assert!(
            f.book.download_schedule().unwrap().pending,
            "an undiscovered header prefix must keep the worker at its work cadence"
        );
        let own = Author::from_ed25519(f.device.public().ed25519_pub);
        let first = log
            .repository()
            .unwrap()
            .committed_headers_page(None, 128)
            .unwrap();
        f.book.discover_receives(None, &first, own).unwrap();
        let state = f.book.download_schedule().unwrap();
        assert!(state.pending && state.preparing);
        let after = f.book.receive_after().unwrap();
        let last = log
            .repository()
            .unwrap()
            .committed_headers_page(after, 128)
            .unwrap();
        f.book.discover_receives(after, &last, own).unwrap();
        assert!(
            !f.book.download_schedule().unwrap().pending,
            "a caught-up empty scheduler must return to the idle backoff"
        );
        assert_eq!(log.repository().unwrap().body_read_counts(), (0, 0));
    }

    #[test]
    fn file_receive_discovery_preserves_account_epochs_and_undiscovered_work() {
        use crate::eventlog::{Author, persist::PersistentEventLog};
        use crate::storage::profile::participant;
        let f = Fixture::new();
        let mut log = PersistentEventLog::open_profile(f.book.profile.clone(), "pw").unwrap();
        let sender = DeviceIdentity::generate();
        let conversation = ConversationId::new([19; 32]);
        let make = |seq| {
            Event::new(
                &sender,
                conversation,
                seq,
                vec![],
                seq,
                1,
                EventKind::FileManifest,
                vec![1],
            )
        };
        let events: Vec<_> = (1..=4).map(make).collect();
        for event in &events[..2] {
            log.append_durable(event.clone()).unwrap();
        }
        let own = Author::from_ed25519(f.device.public().ed25519_pub);
        let first = log
            .repository()
            .unwrap()
            .committed_headers_page(None, 1)
            .unwrap();
        f.book.discover_receives(None, &first, own).unwrap();
        let full_page = log
            .repository()
            .unwrap()
            .committed_headers_page(None, 128)
            .unwrap();
        assert!(
            matches!(
                f.book.discover_receives(None, &full_page, own),
                Err(LogError::StaleCursor)
            ),
            "a partial overlap must not advance past an unprocessed manifest"
        );
        let next = Account::generate();
        participant::prepare_adoption(
            f.book.profile.database(),
            &f.account.public(),
            &next.public(),
        )
        .unwrap();
        participant::finish_adoption(f.book.profile.database(), &next.public()).unwrap();
        assert!(
            matches!(
                f.book.discover_receives(None, &first, own),
                Err(LogError::StaleCursor)
            ),
            "even a fully covered page must reject the retired account owner"
        );
        log.append_durable(events[2].clone()).unwrap();
        let b = IndexedFileBook::open(f.book.profile.clone()).unwrap();
        b.discover_receives(
            None,
            &log.repository()
                .unwrap()
                .committed_headers_page(None, 128)
                .unwrap(),
            own,
        )
        .unwrap();
        assert_eq!(
            b.receive_candidates(conversation, 128, 8 * 1024 * 1024)
                .unwrap(),
            vec![events[2].id],
            "the adopted account must not receive old-account file notices"
        );
        participant::prepare_adoption(
            f.book.profile.database(),
            &next.public(),
            &f.account.public(),
        )
        .unwrap();
        participant::finish_adoption(f.book.profile.database(), &f.account.public()).unwrap();
        log.append_durable(events[3].clone()).unwrap();
        let a = IndexedFileBook::open(f.book.profile.clone()).unwrap();
        let after = a.receive_after().unwrap();
        a.discover_receives(
            after,
            &log.repository()
                .unwrap()
                .committed_headers_page(after, 128)
                .unwrap(),
            own,
        )
        .unwrap();
        let selected: std::collections::HashSet<_> = a
            .receive_candidates(conversation, 128, 8 * 1024 * 1024)
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(
            selected,
            std::collections::HashSet::from([events[0].id, events[1].id, events[3].id])
        );
        assert!(matches!(b.receive_after(), Err(LogError::StaleCursor)));
        assert!(
            matches!(f.book.receive_after(), Err(LogError::StaleCursor)),
            "returning to A must not revive an old A scheduler"
        );
        assert!(
            matches!(
                f.book.forget_receive(events[0].id),
                Err(LogError::StaleCursor)
            ),
            "an old A acknowledgement must not retire resumed A work"
        );
    }
}
