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

#[derive(Clone, Copy)]
pub(in crate::node) struct DispatchCheck<'a> {
    pub file: ConversationId,
    pub manifest: EventId,
    pub recipient: &'a PublicIdentity,
    pub demand: Option<EventId>,
}

// Only the bounded slot numbers are interpolated. All identifiers and
// nullable demands are bound as values. EXISTS preserves the point read's
// any-matching-ordinal rule, including repeated input keys. Cast the
// account parameter just as in DISPATCH_STATE_SQL so a binding change
// does not recompile the entire VALUES statement on SQLCipher.
pub(super) fn dispatch_page_sql(count: usize) -> String {
    use std::fmt::Write;
    let mut sql = String::from("WITH requests(idx,file,manifest,ed,x,demand) AS (VALUES ");
    for i in 0..count {
        if i != 0 {
            sql.push(',');
        }
        write!(&mut sql, "({i},?,?,?,?,?)").expect("format SQL into string");
    }
    sql.push_str(
        ")
        SELECT r.idx FROM requests r WHERE EXISTS(
            SELECT 1 FROM file_book_offers o INDEXED BY file_book_event_offers
            JOIN file_book_custody_dispatch d ON d.account=o.account AND d.ordinal=o.ordinal
              AND d.recipient_ed=r.ed AND d.recipient_x=r.x AND d.demand IS r.demand
            WHERE o.account=CAST(? AS BLOB) AND o.event=r.manifest AND o.file=r.file)",
    );
    sql
}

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

    /// Same scheduling fact as attachment_custody_settled, for one bounded
    /// admission page. Closed recipients are excluded by the consent owner.
    pub(in crate::node) fn attachment_custody_page(
        &self,
        checks: &[DispatchCheck<'_>],
    ) -> Result<Vec<bool>, LogError> {
        if checks.len() > crate::node::file_consent_store::FileConsentStore::ADMISSION_BATCH {
            return Err(LogError::InvalidPageBudget);
        }
        if checks.is_empty() {
            return Ok(Vec::new());
        }
        if let [check] = checks {
            return Ok(vec![self.attachment_custody_settled(
                check.file,
                check.manifest,
                check.recipient,
                check.demand,
            )?]);
        }
        let sql = dispatch_page_sql(checks.len());
        let mut values = Vec::with_capacity(5 * checks.len() + 1);
        for check in checks {
            values.extend([
                Some(check.file.as_bytes().as_slice()),
                Some(check.manifest.as_bytes().as_slice()),
                Some(check.recipient.ed25519_pub.as_slice()),
                Some(check.recipient.x25519_pub.as_slice()),
                check.demand.as_ref().map(|id| id.as_bytes().as_slice()),
            ]);
        }
        values.push(Some(self.account.as_slice()));
        self.profile.database().read(|c| {
            self.check(c)?;
            let mut settled = vec![false; checks.len()];
            let mut statement = c.prepare_cached(&sql)?;
            let mut rows = statement.query(rusqlite::params_from_iter(values))?;
            while let Some(row) = rows.next()? {
                let slot: usize = row.get(0)?;
                settled[slot] = true;
            }
            Ok(settled)
        })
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
