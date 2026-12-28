//! Exact historical dispatch acceptance, never live custody or delivery authority.
use super::indexed::IndexedFileBook;
use crate::{
    eventlog::{ConversationId, EventId, LogError},
    identity::device::PublicIdentity,
};
use rusqlite::{Connection, params};

/// Only a change to the durable dispatch fact advances observable progress.
/// A repeated acceptance can still retire the matching in-flight job.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CustodySettlement {
    MissingOffer,
    Unchanged,
    Changed,
}

const SCHEMA: &str = "
CREATE TABLE file_book_custody_dispatch(account BLOB NOT NULL CHECK(length(account)=32),ordinal INTEGER NOT NULL,recipient_ed BLOB NOT NULL CHECK(length(recipient_ed)=32),recipient_x BLOB NOT NULL CHECK(length(recipient_x)=32),demand BLOB CHECK(demand IS NULL OR length(demand)=32),PRIMARY KEY(account,ordinal,recipient_ed,recipient_x),FOREIGN KEY(account,ordinal) REFERENCES file_book_offers(account,ordinal) ON DELETE CASCADE) WITHOUT ROWID;
";

// Seek the card first. Starting at the dispatch table can visit every
// recipient in the account for a card with no custody record.
pub(super) const CARD_CUSTODY_SQL: &str = "
    SELECT EXISTS(
        SELECT 1 FROM file_book_offers o INDEXED BY file_book_file_offers
        WHERE o.account=CAST(?1 AS BLOB) AND o.file=CAST(?2 AS BLOB)
          AND EXISTS(SELECT 1 FROM file_book_custody_dispatch d
                     WHERE d.account=o.account AND d.ordinal=o.ordinal)
    ), (
        SELECT event FROM file_book_offers INDEXED BY file_book_file_offers
        WHERE account=CAST(?1 AS BLOB) AND file=CAST(?2 AS BLOB) AND author=CAST(?3 AS BLOB)
        ORDER BY ordinal LIMIT 1
    )";

// NULL means no offer. Across matching ordinals preserve the original
// any-acceptance rule, including the initial NULL demand.
pub(super) const DISPATCH_STATE_SQL: &str = "
    SELECT MAX(d.ordinal IS NOT NULL)
    FROM file_book_offers o INDEXED BY file_book_event_offers
    LEFT JOIN file_book_custody_dispatch d ON d.account=o.account AND d.ordinal=o.ordinal
        AND d.recipient_ed=CAST(?4 AS BLOB) AND d.recipient_x=CAST(?5 AS BLOB)
        AND d.demand IS CAST(?6 AS BLOB)
    WHERE o.account=CAST(?1 AS BLOB) AND o.file=CAST(?2 AS BLOB) AND o.event=CAST(?3 AS BLOB)";

pub(super) fn initialize_on(c: &Connection) -> Result<(), LogError> {
    let present: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='file_book_custody_dispatch')",
        [],
        |r| r.get(0),
    )?;
    if !present {
        c.execute_batch(SCHEMA)?;
    }
    crate::storage::profile::manifest::validate_ddl(c, SCHEMA)
}

impl IndexedFileBook {
    pub(crate) fn custody_dispatch_status(
        &self,
        file: ConversationId,
        author: &crate::eventlog::Author,
    ) -> Result<(bool, Option<EventId>), LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            let (confirmed, outgoing): (bool, Option<Vec<u8>>) =
                c.prepare_cached(CARD_CUSTODY_SQL)?.query_row(
                    params![
                        self.account.as_slice(),
                        file.as_bytes().as_slice(),
                        author.ed25519_pub().as_slice()
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
            let outgoing = outgoing
                .map(|id| {
                    id.try_into()
                        .map(EventId::new)
                        .map_err(|_| LogError::IncompatibleEventSchema)
                })
                .transpose()?;
            Ok((confirmed, outgoing))
        })
    }

    /// A previous dispatch for this exact demand was durably accepted. This
    /// fact grants no access and makes no assertion about current remote bytes.
    pub(crate) fn attachment_custody_settled(
        &self,
        file: ConversationId,
        manifest: EventId,
        recipient: &PublicIdentity,
        demand: Option<EventId>,
    ) -> Result<bool, LogError> {
        Ok(self.dispatch_state(file, manifest, recipient, demand)? == Some(true))
    }

    fn dispatch_state(
        &self,
        file: ConversationId,
        manifest: EventId,
        recipient: &PublicIdentity,
        demand: Option<EventId>,
    ) -> Result<Option<bool>, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            Ok(c.prepare_cached(DISPATCH_STATE_SQL)?.query_row(
                params![
                    self.account.as_slice(),
                    file.as_bytes().as_slice(),
                    manifest.as_bytes().as_slice(),
                    recipient.ed25519_pub.as_slice(),
                    recipient.x25519_pub.as_slice(),
                    demand.as_ref().map(|id| id.as_bytes().as_slice()),
                ],
                |r| r.get(0),
            )?)
        })
    }

    /// Called by the serialized producer only after actual upload and HAVE.
    /// Repeating a settled token performs no write transaction.
    pub(crate) fn settle_attachment_custody(
        &self,
        file: ConversationId,
        manifest: EventId,
        recipient: &PublicIdentity,
        demand: Option<EventId>,
    ) -> Result<CustodySettlement, LogError> {
        match self.dispatch_state(file, manifest, recipient, demand)? {
            Some(true) => return Ok(CustodySettlement::Unchanged),
            None => return Ok(CustodySettlement::MissingOffer),
            Some(false) => {}
        }
        self.profile.database().transaction(|c| {
            self.check(c)?;
            let Some(ordinal) = self.manifest_ordinal_on(c, file, manifest)? else {
                return Ok(CustodySettlement::MissingOffer);
            };
            let changed = c.prepare_cached("INSERT INTO file_book_custody_dispatch VALUES(?1,?2,?3,?4,?5) ON CONFLICT(account,ordinal,recipient_ed,recipient_x) DO UPDATE SET demand=excluded.demand WHERE demand IS NOT excluded.demand")?
                .execute(params![self.account.as_slice(), ordinal, recipient.ed25519_pub.as_slice(), recipient.x25519_pub.as_slice(), demand.as_ref().map(|id| id.as_bytes().as_slice())])?;
            // Another producer may have settled the same demand after our read.
            Ok(if changed == 0 {
                CustodySettlement::Unchanged
            } else {
                CustodySettlement::Changed
            })
        })
    }
}
