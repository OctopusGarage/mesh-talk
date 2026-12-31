//! Public browser custody inside the relay's leased, encrypted profile.
pub mod alerts;
pub mod directory;
mod export;
mod passkeys;
pub mod restore;
pub mod routes;
use super::browser_mail_page::BrowserMailPage;
use crate::{eventlog::LogError, storage::profile::context::ProfileStorage};
use mesh_talk_protocol::mailbox::browser::{
    EnvelopeClass, PublicDeposit, classify_envelope, public_deposit,
};
use routes::Access;
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use tokio::sync::watch;

const RETENTION_MS: i64 = mesh_talk_protocol::mailbox::browser::PUBLIC_RETENTION_MS as i64;
const MAX_WIRE_CURSOR: i64 = (1 << 53) - 1;
const EXPIRE_BATCH: i64 = 64;

#[derive(Debug, PartialEq, Eq)]
pub enum DepositChange {
    RouteAdded,
    MailAdded { account_route: bool },
}

#[derive(Clone)]
pub struct PublicCustody {
    profile: Arc<ProfileStorage>,
    changes: watch::Sender<u64>,
    alert_wake: Arc<tokio::sync::Notify>,
}

impl PublicCustody {
    pub(super) fn existing(profile: Arc<ProfileStorage>) -> Result<Option<Self>, LogError> {
        let exists = profile.database().read(|db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='public_custody_cursor')",
                [],
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        exists.then(|| Self::open(profile)).transpose()
    }

    pub(super) fn open(profile: Arc<ProfileStorage>) -> Result<Self, LogError> {
        profile.database().transaction(Self::create_tables)?;
        Ok(Self::new(profile))
    }

    fn create_tables(db: &rusqlite::Transaction<'_>) -> Result<(), LogError> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS public_custody_cursor(
                     account BLOB PRIMARY KEY CHECK(length(account)=32),
                     high_water INTEGER NOT NULL CHECK(high_water BETWEEN 1 AND 9007199254740991)
                 ) STRICT, WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS public_custody_mail(
                     account BLOB NOT NULL REFERENCES public_custody_cursor(account),
                     mailbox BLOB NOT NULL CHECK(length(mailbox)=32),
                     id BLOB NOT NULL CHECK(length(id)=32),
                     cursor INTEGER NOT NULL CHECK(cursor BETWEEN 1 AND 9007199254740991),
                     expires INTEGER NOT NULL CHECK(expires BETWEEN 1 AND 9007199254740991),
                     wire BLOB NOT NULL CHECK(length(wire) BETWEEN 32 AND 65519),
                     PRIMARY KEY(account,id),
                     UNIQUE(account,cursor)
                 ) STRICT, WITHOUT ROWID;
                 CREATE INDEX IF NOT EXISTS public_custody_page
                 ON public_custody_mail(account,mailbox,cursor);
                 CREATE INDEX IF NOT EXISTS public_custody_expiry
                 ON public_custody_mail(expires,account,id);
                 CREATE TABLE IF NOT EXISTS public_custody_retired(
                     account BLOB NOT NULL REFERENCES public_custody_cursor(account),
                     id BLOB NOT NULL CHECK(length(id)=32),
                     cursor INTEGER NOT NULL,
                     expires INTEGER NOT NULL,
                     PRIMARY KEY(account,id),
                     UNIQUE(account,cursor)
                 ) STRICT, WITHOUT ROWID;
                 CREATE INDEX IF NOT EXISTS public_custody_retired_expiry
                 ON public_custody_retired(expires,account,id);",
        )?;
        alerts::create_tables(db)?;
        directory::create_tables(db)?;
        passkeys::create_tables(db)?;
        routes::create_tables(db)
    }

    fn new(profile: Arc<ProfileStorage>) -> Self {
        Self {
            profile,
            changes: watch::channel(0).0,
            alert_wake: Arc::default(),
        }
    }

    pub fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// The caller owns authorization through commit. Signature verification may
    /// reject the envelope before opening the write transaction.
    pub fn deposit(
        &self,
        account: &[u8; 32],
        mailbox: &[u8; 32],
        wire: &[u8],
        access: Access,
    ) -> Result<(i64, u64, Option<DepositChange>), LogError> {
        self.deposit_until(account, mailbox, wire, access, None)
    }

    pub fn deposit_until(
        &self,
        account: &[u8; 32],
        mailbox: &[u8; 32],
        wire: &[u8],
        access: Access,
        deadline: Option<i64>,
    ) -> Result<(i64, u64, Option<DepositChange>), LogError> {
        let class = classify_envelope(wire, mailbox);
        if class == EnvelopeClass::Invalid {
            return Err(LogError::AdmissionRejected(
                "invalid public custody envelope".into(),
            ));
        }
        let id = &wire[..32];
        let (cursor, expires, appended, route, queued) =
            self.profile.database().transaction(|db| {
                let now = sql_timestamp(super::plain_custody::unix_ms())?;
                if deadline.is_some_and(|end| end <= now) {
                    return Err(LogError::RelayMailboxUnavailable);
                }
                let route = routes::authorize(db, account, mailbox, access, now)?;
                let existing = db
                    .prepare_cached(
                        "SELECT cursor,expires FROM public_custody_mail
                 WHERE account=?1 AND id=?2",
                    )?
                    .query_row(params![account.as_slice(), id], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
                    })
                    .optional()?;
                let decide = |rows, bytes| {
                    public_deposit(
                        now,
                        existing.map(|(_, expiry)| expiry),
                        rows,
                        bytes,
                        wire.len() as u32,
                        matches!(access, Access::ScopedBridge(_)),
                    )
                };
                if let Some((cursor, expires)) =
                    existing.filter(|_| decide(None, None) == PublicDeposit::Reuse)
                {
                    let end = expires.min(deadline.unwrap_or(expires));
                    if end < expires {
                        db.execute(
                            "UPDATE public_custody_mail SET expires=?3 WHERE account=?1 AND id=?2",
                            params![account.as_slice(), id, end],
                        )?;
                    }
                    return Ok((cursor, end, false, route, false));
                }
                let owner = account.as_slice();
                if db.prepare_cached("SELECT EXISTS(SELECT 1 FROM public_custody_retired
                    WHERE account=?1 AND id=?2 AND expires>?3)")?
                    .query_row(params![owner,id,now], |r| r.get::<_,bool>(0))? {
                    return Err(LogError::RelayCopyRetired);
                }
                db.prepare_cached(
                    "DELETE FROM public_custody_mail WHERE account=?1 AND expires<=?2",
                )?.execute(params![owner, now])?;
                let (mut rows, mut bytes): (u32, u32) = db
                    .prepare_cached(
                        "SELECT COUNT(*),COALESCE(SUM(length(wire)),0) FROM public_custody_mail
                 WHERE account=?1",
                    )?
                    .query_row([owner], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })?;
                let mut decision = decide(Some(rows), Some(bytes));
                let mut through = None;
                if decision == PublicDeposit::Full {
                    let mut stmt = db.prepare_cached("SELECT cursor,length(wire) FROM public_custody_mail
                         WHERE account=?1 ORDER BY cursor")?;
                    let mut oldest = stmt.query([owner])?;
                    while let Some(row) = oldest.next()? {
                        rows = rows.checked_sub(1).ok_or(LogError::RepositoryCounterExhausted)?;
                        bytes = bytes.checked_sub(row.get(1)?).ok_or(LogError::RepositoryCounterExhausted)?;
                        decision = decide(Some(rows), Some(bytes));
                        if decision != PublicDeposit::Full {
                            through = Some(row.get::<_,i64>(0)?);
                            break;
                        }
                    }
                }
                if !matches!(
                    decision,
                    PublicDeposit::Append | PublicDeposit::AppendAndNotify
                ) {
                    return Err(LogError::RelayCapacityUnavailable);
                }
                if let Some(last) = through {
                    db.execute("INSERT OR REPLACE INTO public_custody_retired(account,id,cursor,expires)
                         SELECT account,id,cursor,expires FROM public_custody_mail WHERE account=?1 AND cursor<=?2",
                         params![owner,last])?;
                    db.execute("DELETE FROM public_custody_retired WHERE account=?1 AND cursor<=(
                         SELECT cursor FROM public_custody_retired WHERE account=?1 ORDER BY cursor DESC LIMIT 1 OFFSET 1024)", [owner])?;
                    db.execute("DELETE FROM public_custody_mail WHERE account=?1 AND cursor<=?2",
                         params![owner,last])?;
                }
                let cursor = db
                    .prepare_cached(
                        "INSERT INTO public_custody_cursor(account,high_water) VALUES(?1,1)
                 ON CONFLICT(account) DO UPDATE SET high_water=high_water+1
                 WHERE high_water<?2 RETURNING high_water",
                    )?
                    .query_row(params![account.as_slice(), MAX_WIRE_CURSOR], |row| {
                        row.get::<_, i64>(0)
                    })
                    .optional()?
                    .ok_or(LogError::RepositoryCounterExhausted)?;
                let expires = now
                    .checked_add(RETENTION_MS)
                    .ok_or(LogError::ClockExhausted)?
                    .min(deadline.unwrap_or(i64::MAX));
                db.prepare_cached(
                    "INSERT INTO public_custody_mail(account,mailbox,id,cursor,expires,wire)
                 VALUES(?1,?2,?3,?4,?5,?6)",
                )?
                .execute(params![
                    account.as_slice(),
                    mailbox.as_slice(),
                    id,
                    cursor,
                    expires,
                    wire
                ])?;
                let queued = match (decision, access) {
                    (PublicDeposit::AppendAndNotify, Access::ScopedBridge(sender))
                        if class == EnvelopeClass::Normal =>
                    {
                        alerts::enqueue(db, account, mailbox, &sender, now)?
                    }
                    _ => false,
                };
                Ok((cursor, expires, true, route, queued))
            })?;
        if queued {
            self.alert_wake.notify_one();
        }
        if appended {
            self.changes
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
        Ok((
            cursor,
            u64::try_from(expires).map_err(|_| LogError::ClockExhausted)?,
            if route == routes::RouteState::Added {
                Some(DepositChange::RouteAdded)
            } else {
                appended.then_some(DepositChange::MailAdded {
                    account_route: route == routes::RouteState::Active,
                })
            },
        ))
    }

    pub fn read_page(
        &self,
        account: &[u8; 32],
        mailbox: &[u8; 32],
        after: i64,
        access: Access,
        reader: &[u8; 32],
    ) -> Result<BrowserMailPage, LogError> {
        self.profile.database().transaction(|db| {
            let now = sql_timestamp(super::plain_custody::unix_ms())?;
            if access == Access::AccountBridge {
                routes::authorize(db, account, mailbox, access, now)?;
            }
            let mut statement = db.prepare_cached(
                "SELECT id,cursor,wire,expires FROM public_custody_mail
                 WHERE account=?1 AND mailbox=?2 AND cursor>?3 AND expires>?4
                 ORDER BY cursor LIMIT ?5",
            )?;
            let mut rows = statement.query(params![
                account.as_slice(),
                mailbox.as_slice(),
                after,
                now,
                BrowserMailPage::scan_limit(),
            ])?;
            let mut page = BrowserMailPage::default();
            while let Some(row) = rows.next()? {
                let id = row.get(0)?;
                let cursor = row.get(1)?;
                let wire: Vec<u8> = row.get(2)?;
                if !page.append(id, cursor, wire, row.get(3)?) {
                    break;
                }
            }
            // Only an already advanced, authenticated cursor acknowledges
            // the tail. Returning the last nonempty page is not an ACK.
            if page.items.is_empty() && !page.more {
                db.prepare_cached(
                    "UPDATE public_alerts SET due=NULL,revision=hex(randomblob(16))
                     WHERE account=?1 AND mailbox=?2 AND device=?3 AND due IS NOT NULL
                     AND attempts<>?4",
                )?
                .execute(params![
                    account,
                    mailbox,
                    reader,
                    alerts::UNSENT_TEST
                ])?;
            }
            Ok(page)
        })
    }

    pub fn watch_cursors(
        &self,
        account: &[u8; 32],
        mailboxes: &[[u8; 32]],
    ) -> Result<Vec<Option<i64>>, LogError> {
        if mailboxes.len() > 64 {
            return Err(LogError::InvalidPageBudget);
        }
        let now = sql_timestamp(super::plain_custody::unix_ms())?;
        self.profile.database().read(|db| {
            let mut query = db.prepare_cached(
                "SELECT cursor FROM public_custody_mail
                 WHERE account=?1 AND mailbox=?2 AND expires>?3 ORDER BY cursor DESC LIMIT 1",
            )?;
            mailboxes
                .iter()
                .map(|mailbox| {
                    Ok(query
                        .query_row(
                            params![account.as_slice(), mailbox.as_slice(), now],
                            |row| row.get(0),
                        )
                        .optional()?)
                })
                .collect()
        })
    }

    /// One bounded expiry slice. The relay maintenance owner schedules the
    /// returned absolute deadline and sleeps indefinitely if the index is empty.
    pub(super) fn maintain(&self, now: u64) -> Result<Option<u64>, LogError> {
        let now = sql_timestamp(now)?;
        let next = |db: &rusqlite::Connection| -> Result<Option<i64>, LogError> {
            Ok(db
                .prepare_cached(
                    "SELECT MIN(deadline) FROM (
                    SELECT MIN(expires) AS deadline FROM public_custody_mail
                    UNION ALL SELECT MIN(expires) FROM public_custody_retired)",
                )?
                .query_row([], |row| row.get(0))?)
        };
        let deadline = self.profile.database().read(next)?;
        if deadline.is_none_or(|at| at > now) {
            return public_deadline(deadline);
        }
        let (changes, deadline) = self.profile.database().transaction(|db| {
            let removed = db.prepare_cached(
                "DELETE FROM public_custody_mail WHERE (account,id) IN (
                     SELECT account,id FROM public_custody_mail WHERE expires<=?1 ORDER BY expires LIMIT ?2
                 )",
            )?.execute(params![now, EXPIRE_BATCH])?;
            db.prepare_cached(
                "DELETE FROM public_custody_retired WHERE (account,id) IN (
                     SELECT account,id FROM public_custody_retired WHERE expires<=?1 ORDER BY expires LIMIT ?2
                 )",
            )?.execute(params![now, EXPIRE_BATCH - removed as i64])?;
            Ok((removed, next(db)?))
        })?;
        if changes != 0 {
            self.changes
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
        public_deadline(deadline)
    }
}

fn sql_timestamp(now: u64) -> Result<i64, LogError> {
    i64::try_from(now).map_err(|_| LogError::ClockExhausted)
}

fn public_deadline(deadline: Option<i64>) -> Result<Option<u64>, LogError> {
    deadline
        .map(|value| u64::try_from(value).map_err(|_| LogError::ClockExhausted))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        eventlog::{ConversationId, Event, EventKind},
        identity::device::DeviceIdentity,
        postoffice::{IndexedPostOffice, opaque::RelayMailbox},
        storage::profile::ProfileStorageLease,
    };

    #[test]
    fn custody_isolates_account_quotas_and_preserves_cursor_after_expiry() {
        let root = tempfile::tempdir().unwrap();
        let office = DeviceIdentity::generate();
        let (ed, x) = office.secret_bytes();
        let sender = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let mailbox = RelayMailbox::federated(&sender, &recipient.public()).unwrap();
        let envelope = |seq| {
            mailbox
                .wrap(&Event::new(
                    &sender,
                    ConversationId::new([19; 32]),
                    seq,
                    vec![],
                    seq,
                    seq,
                    EventKind::Message,
                    vec![7; 128],
                ))
                .unwrap()
        };
        let open = || {
            IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "test-password",
                DeviceIdentity::from_secret_bytes(ed, x),
            )
            .unwrap()
        };
        let event = envelope(1);
        let wire = bincode::serialize(&event).unwrap();
        let box_id = event.conversation_id.as_bytes();
        let first = [1; 32];
        let second = [2; 32];

        let mut office = open();
        let public = office.enable_public_custody().unwrap();
        let mut invalid = wire.clone();
        invalid[0] ^= 1;
        assert!(matches!(
            public.deposit(&first, box_id, &invalid, Access::Scoped),
            Err(LogError::AdmissionRejected(_))
        ));
        let (cursor, expires, _) = public
            .deposit(&first, box_id, &wire, Access::Scoped)
            .unwrap();
        assert_eq!(cursor, 1);
        for sequence in 2..=256 {
            let wire = bincode::serialize(&envelope(sequence)).unwrap();
            assert_eq!(
                public
                    .deposit(&first, box_id, &wire, Access::Scoped)
                    .unwrap()
                    .0,
                sequence as i64
            );
        }
        let page = public
            .read_page(&first, box_id, 0, Access::Scoped, &[7; 32])
            .unwrap();
        assert_eq!(page.items.len(), 8);
        assert_eq!(page.items[0].cursor, 1);
        assert_eq!(page.items[7].cursor, 8);
        assert!(page.more);
        let tail = public
            .read_page(&first, box_id, 254, Access::Scoped, &[7; 32])
            .unwrap();
        assert_eq!(tail.items.len(), 2);
        assert_eq!(tail.items[0].cursor, 255);
        assert_eq!(tail.items[1].cursor, 256);
        assert!(!tail.more);
        let overflow = bincode::serialize(&envelope(257)).unwrap();
        assert_eq!(
            public
                .deposit(&first, box_id, &wire, Access::Scoped)
                .unwrap(),
            (cursor, expires, None)
        );
        assert_eq!(
            public
                .deposit(&first, box_id, &overflow, Access::Scoped)
                .unwrap()
                .0,
            257
        );
        assert!(matches!(
            public.deposit(&first, box_id, &wire, Access::Scoped),
            Err(LogError::RelayCopyRetired)
        ));
        assert_eq!(
            public
                .read_page(&first, box_id, 0, Access::Scoped, &[7; 32])
                .unwrap()
                .items[0]
                .cursor,
            2
        );
        assert!(
            public
                .read_page(&second, box_id, 0, Access::Scoped, &[7; 32])
                .unwrap()
                .items
                .is_empty()
        );
        assert_eq!(public.watch_cursors(&second, &[*box_id]).unwrap(), [None]);
        assert!(
            office
                .browser_mail_page(&event.conversation_id, 0)
                .unwrap()
                .items
                .is_empty()
        );
        assert_eq!(
            public
                .deposit(&second, box_id, &wire, Access::Scoped)
                .unwrap()
                .0,
            1
        );
        public
            .profile
            .database()
            .transaction(|db| {
                db.execute(
                    "UPDATE public_custody_mail SET expires=1 WHERE account=?1",
                    [first.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        let now = super::super::plain_custody::unix_ms();
        assert_eq!(
            public
                .read_page(&second, box_id, 0, Access::Scoped, &[7; 32])
                .unwrap()
                .items[0]
                .wire,
            wire
        );
        assert!(
            public
                .read_page(&first, box_id, 0, Access::Scoped, &[7; 32])
                .unwrap()
                .items
                .is_empty()
        );
        assert!(public.maintain(now).unwrap().is_some());
        let remaining: u32 = public
            .profile
            .database()
            .read(|db| {
                Ok(db.query_row(
                    "SELECT COUNT(*) FROM public_custody_mail WHERE account=?1",
                    [first.as_slice()],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(remaining, 192);

        drop(public);
        drop(office);

        let mut office = open();
        assert!(office.public_custody.is_some());
        let public = office.enable_public_custody().unwrap();
        assert!(matches!(
            public.deposit(&first, box_id, &wire, Access::Scoped),
            Err(LogError::RelayCopyRetired)
        ));
        assert_eq!(
            public
                .deposit(&first, box_id, &overflow, Access::Scoped)
                .unwrap()
                .0,
            258
        );
        assert_eq!(
            public.watch_cursors(&first, &[*box_id]).unwrap(),
            [Some(258)]
        );
        assert_eq!(
            public.watch_cursors(&second, &[*box_id]).unwrap(),
            [Some(1)]
        );

        // Replay the same ID before maintenance reclaims its expired row.
        public
            .profile
            .database()
            .transaction(|db| {
                db.execute(
                    "UPDATE public_custody_mail SET expires=1 WHERE account=?1 AND cursor=258",
                    [first.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        let (next, deadline, _) = public
            .deposit(&first, box_id, &overflow, Access::Scoped)
            .unwrap();
        assert_eq!(next, 259);
        assert!(deadline > 1);
    }
}
