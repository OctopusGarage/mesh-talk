//! Durable checkpoints for a native office connection.
use crate::{
    eventlog::LogError,
    storage::profile::context::{ProfileStorage, RELAY_EVENTS},
};
use rusqlite::{OptionalExtension, params};
use std::{collections::HashSet, sync::Arc};

pub const MAX_ACCOUNT_ROUTES: usize = 256;
const MAX_SCOPES: i64 = 512;
const MAX_CURSOR: i64 = (1 << 53) - 1;

#[derive(Clone)]
pub struct OfficeIngress {
    profile: Arc<ProfileStorage>,
    scope: [u8; 96],
}

impl OfficeIngress {
    pub(super) fn open(
        profile: Arc<ProfileStorage>,
        peer: [u8; 32],
        account: [u8; 32],
        mailbox: [u8; 32],
    ) -> Result<Self, LogError> {
        let mut scope = [0; 96];
        scope[..32].copy_from_slice(&peer);
        scope[32..64].copy_from_slice(&account);
        scope[64..].copy_from_slice(&mailbox);
        profile.database().transaction(|db| {
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS office_ingress_checkpoint(
                    scope BLOB PRIMARY KEY CHECK(length(scope)=96),
                    cursor INTEGER NOT NULL CHECK(cursor BETWEEN 1 AND 9007199254740991)
                ) STRICT, WITHOUT ROWID;
                CREATE TABLE IF NOT EXISTS office_export_checkpoint(
                    scope BLOB PRIMARY KEY CHECK(length(scope)=96),
                    cursor INTEGER NOT NULL CHECK(cursor BETWEEN 0 AND 9007199254740991)
                ) STRICT, WITHOUT ROWID;
                CREATE TABLE IF NOT EXISTS office_export_activation(
                    scope BLOB PRIMARY KEY REFERENCES office_export_checkpoint(scope),
                    phone BLOB NOT NULL CHECK(length(phone)=32)
                ) STRICT, WITHOUT ROWID;
                CREATE TABLE IF NOT EXISTS office_account_inventory(
                    scope BLOB PRIMARY KEY CHECK(length(scope)=96),
                    absent_since INTEGER CHECK(absent_since>=0)
                ) STRICT, WITHOUT ROWID;
                CREATE TABLE IF NOT EXISTS office_export_exclusion(
                    scope BLOB NOT NULL REFERENCES office_export_checkpoint(scope),
                    id BLOB NOT NULL CHECK(length(id)=32),
                    PRIMARY KEY(scope,id)
                ) STRICT, WITHOUT ROWID;
                CREATE TABLE IF NOT EXISTS office_export_echo(
                    scope BLOB NOT NULL REFERENCES office_export_checkpoint(scope),
                    domain BLOB NOT NULL CHECK(length(domain)=16),
                    id BLOB NOT NULL CHECK(length(id)=32),
                    PRIMARY KEY(scope,id),
                    FOREIGN KEY(domain,id) REFERENCES retained_events(domain,id) ON DELETE CASCADE
                ) STRICT, WITHOUT ROWID;
                CREATE INDEX IF NOT EXISTS office_export_echo_event ON office_export_echo(domain,id);",
            )?;
            Ok(())
        })?;
        Ok(Self { profile, scope })
    }

    /// The pinned account inventory owns membership. An absent route keeps
    /// its boundary for one retention window so reconnection can resume it.
    pub fn reconcile_inventory(&self, mailboxes: &[[u8; 32]]) -> Result<(), LogError> {
        self.reconcile_inventory_exports(mailboxes).map(drop)
    }

    /// Return the already activated, ungated scopes of this exact inventory.
    /// A hint for live routing only. Export still checks the current grant,
    /// exclusions and cursor before each submission.
    pub fn reconcile_inventory_exports(
        &self,
        mailboxes: &[[u8; 32]],
    ) -> Result<HashSet<[u8; 32]>, LogError> {
        if mailboxes.len() > MAX_ACCOUNT_ROUTES {
            return Err(LogError::InvalidPageBudget);
        }
        let active: HashSet<_> = mailboxes.iter().copied().collect();
        if active.len() != mailboxes.len() {
            return Err(LogError::InvalidPageBudget);
        }
        let now = super::network::unix_now() as i64;
        let cutoff = now.saturating_sub(super::MAX_RELAY_AGE.as_secs() as i64);
        let owner = &self.scope[..64];
        self.profile.database().transaction(|db| {
            let mut statement = db.prepare_cached(
                "SELECT scope,absent_since FROM office_account_inventory WHERE substr(scope,1,64)=?1",
            )?;
            let rows = statement.query_map([owner], |row| {
                Ok((row.get::<_, [u8; 96]>(0)?, row.get::<_, Option<i64>>(1)?))
            })?.collect::<Result<Vec<_>, _>>()?;
            let mut new = active.clone();
            for (scope, absent) in rows {
                let mailbox: [u8; 32] = scope[64..].try_into().expect("mailbox scope");
                if new.remove(&mailbox) {
                    if absent.is_some() {
                        db.execute("UPDATE office_account_inventory SET absent_since=NULL WHERE scope=?1", [scope.as_slice()])?;
                    }
                } else if absent.is_some_and(|since| since <= cutoff) {
                    for table in ["office_export_echo", "office_export_exclusion",
                        "office_export_activation", "office_export_checkpoint",
                        "office_ingress_checkpoint", "office_account_inventory"] {
                        db.prepare_cached(&format!("DELETE FROM {table} WHERE scope=?1"))?
                            .execute([scope.as_slice()])?;
                    }
                } else if absent.is_none() {
                    db.execute("UPDATE office_account_inventory SET absent_since=?2 WHERE scope=?1",
                        params![scope.as_slice(), now])?;
                }
            }
            for mailbox in new {
                let mut scope = self.scope;
                scope[64..].copy_from_slice(&mailbox);
                let inserted = db.execute(
                    "INSERT INTO office_account_inventory(scope)
                     SELECT ?1 WHERE (SELECT count(*) FROM office_account_inventory)< ?2",
                    params![scope.as_slice(), MAX_SCOPES],
                )?;
                if inserted != 1 {
                    return Err(LogError::RelayCapacityUnavailable);
                }
            }
            // Local work is bounded by MAX_SCOPES. Restore in this
            // transaction so a slow first remote page cannot hide every
            // previously authorized mailbox after a process restart.
            let mut ready = db.prepare_cached(
                "SELECT substr(i.scope,65,32) FROM office_account_inventory i
                 JOIN office_export_checkpoint e ON e.scope=i.scope
                 LEFT JOIN office_export_activation a ON a.scope=i.scope
                 WHERE substr(i.scope,1,64)=?1 AND i.absent_since IS NULL AND a.scope IS NULL",
            )?;
            let scopes = ready.query_map([owner], |row| row.get::<_, [u8; 32]>(0))?;
            Ok(scopes.collect::<Result<HashSet<_>, _>>()?)
        })
    }

    pub fn cursor(&self) -> Result<i64, LogError> {
        self.profile.database().read(|db| {
            Ok(db
                .prepare_cached("SELECT cursor FROM office_ingress_checkpoint WHERE scope=?1")?
                .query_row([self.scope.as_slice()], |row| row.get(0))
                .optional()?
                .unwrap_or(0))
        })
    }

    /// Capture the export boundary and excluded envelope IDs in the same transaction.
    /// An earlier envelope readmitted at a later ordinal must still stay local.
    pub fn enable_export(&self) -> Result<(), LogError> {
        self.enable_export_for(None)
    }

    pub fn activate_export(&self, phone: &[u8; 32]) -> Result<(), LogError> {
        self.enable_export_for(Some(phone))
    }

    pub fn export_activated(&self, phone: &[u8; 32]) -> Result<bool, LogError> {
        self.profile
            .database()
            .read(|db| self.export_ready_on(db, Some(phone)))
    }

    fn export_ready_on(
        &self,
        db: &rusqlite::Connection,
        phone: Option<&[u8; 32]>,
    ) -> Result<bool, LogError> {
        let approval: Option<Option<[u8; 32]>> = db
            .prepare_cached(
                "SELECT a.phone FROM office_export_checkpoint c
                 LEFT JOIN office_export_activation a ON a.scope=c.scope WHERE c.scope=?1",
            )?
            .query_row([self.scope.as_slice()], |row| row.get(0))
            .optional()?;
        match approval {
            None => Ok(false),
            Some(existing) if existing.as_ref() == phone => Ok(true),
            Some(_) => Err(LogError::AdmissionRejected(
                "office export authority changed".into(),
            )),
        }
    }

    fn enable_export_for(&self, phone: Option<&[u8; 32]>) -> Result<(), LogError> {
        self.profile.database().transaction(|db| {
            if self.export_ready_on(db, phone)? {
                return Ok(());
            }
            let mailbox = &self.scope[64..];
            let created = db.execute(
                "INSERT INTO office_export_checkpoint(scope,cursor)
                 SELECT ?1,coalesce((SELECT max(commit_ordinal)+1 FROM retained_events
                   WHERE domain=?2 AND conversation=?3),0)
                 WHERE (SELECT count(*) FROM office_export_checkpoint)< ?4",
                params![
                    self.scope.as_slice(),
                    RELAY_EVENTS.0.as_slice(),
                    mailbox,
                    MAX_SCOPES
                ],
            )?;
            if created == 0 {
                return Err(LogError::RelayCapacityUnavailable);
            }
            db.execute(
                "INSERT INTO office_export_exclusion(scope,id)
                 SELECT ?1,id FROM retained_events WHERE domain=?2 AND conversation=?3",
                params![self.scope.as_slice(), RELAY_EVENTS.0.as_slice(), mailbox],
            )?;
            Self::check_exclusion_budget(db)?;
            if let Some(phone) = phone {
                db.execute(
                    "INSERT INTO office_export_activation(scope,phone) VALUES(?1,?2)",
                    params![self.scope.as_slice(), phone.as_slice()],
                )?;
            }
            Ok(())
        })
    }

    fn export_cursor_on(&self, db: &rusqlite::Connection) -> Result<i64, LogError> {
        db.prepare_cached("SELECT cursor FROM office_export_checkpoint WHERE scope=?1")?
            .query_row([self.scope.as_slice()], |row| row.get(0))
            .optional()?
            .ok_or(LogError::RelayCapacityUnavailable)
    }

    fn check_exclusion_budget(db: &rusqlite::Connection) -> Result<(), LogError> {
        let count: i64 = db
            .prepare_cached("SELECT count(*) FROM office_export_exclusion")?
            .query_row([], |row| row.get(0))?;
        if count > super::MAX_RELAY_EVENTS as i64 {
            return Err(LogError::RelayCapacityUnavailable);
        }
        Ok(())
    }

    pub fn export_cursor(&self) -> Result<i64, LogError> {
        self.profile.database().read(|db| self.export_cursor_on(db))
    }

    pub(super) fn mark_echo_on(
        &self,
        db: &rusqlite::Connection,
        id: &[u8; 32],
    ) -> Result<(), LogError> {
        // An import is never a local publication, even on another armed
        // route. The last 32 bytes of each bounded scope are the mailbox.
        db.prepare_cached(
            "INSERT OR IGNORE INTO office_export_echo(scope,domain,id)
             SELECT scope,?2,?3 FROM office_export_checkpoint WHERE substr(scope,65,32)=?1",
        )?
        .execute(params![
            &self.scope[64..],
            RELAY_EVENTS.0.as_slice(),
            id.as_slice()
        ])?;
        Ok(())
    }

    pub(super) fn matches(&self, profile: &Arc<ProfileStorage>, mailbox: &[u8; 32]) -> bool {
        Arc::ptr_eq(&self.profile, profile) && &self.scope[64..] == mailbox
    }

    pub fn export_excluded(&self, id: &[u8; 32]) -> Result<bool, LogError> {
        self.profile.database().read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM office_export_exclusion WHERE scope=?1 AND id=?2
                     UNION ALL SELECT 1 FROM office_export_echo WHERE scope=?1 AND id=?2)",
                )?
                .query_row(params![self.scope.as_slice(), id.as_slice()], |row| {
                    row.get(0)
                })?)
        })
    }

    /// A verified deposit ahead of the cursor belongs only to this exact upstream.
    /// The regular scan consumes the marker, or retention removes it with the row.
    pub fn exported_ahead(&self, id: &[u8; 32], cursor: i64) -> Result<(), LogError> {
        self.profile.database().transaction(|db| {
            if self.export_cursor_on(db)? < cursor {
                db.prepare_cached(
                    "INSERT OR IGNORE INTO office_export_echo(scope,domain,id)
                     SELECT ?1,domain,id FROM retained_events
                     WHERE domain=?2 AND id=?3 AND conversation=?4 AND commit_ordinal=?5",
                )?
                .execute(params![
                    self.scope.as_slice(),
                    RELAY_EVENTS.0.as_slice(),
                    id.as_slice(),
                    &self.scope[64..],
                    cursor.checked_sub(1).ok_or(LogError::StaleCursor)?
                ])?;
            }
            Ok(())
        })
    }

    /// Advance after verifying remote custody or encountering a local exclusion.
    pub fn advance_export(
        &self,
        previous: i64,
        cursor: i64,
        id: &[u8; 32],
    ) -> Result<(), LogError> {
        if cursor <= previous || cursor > MAX_CURSOR {
            return Err(LogError::StaleCursor);
        }
        self.profile.database().transaction(|db| {
            let updated = db
                .prepare_cached(
                    "UPDATE office_export_checkpoint SET cursor=?2 WHERE scope=?1 AND cursor=?3",
                )?
                .execute(params![self.scope.as_slice(), cursor, previous])?;
            if updated != 1 {
                return Err(LogError::StaleCursor);
            }
            db.prepare_cached("DELETE FROM office_export_echo WHERE scope=?1 AND id=?2")?
                .execute(params![self.scope.as_slice(), id.as_slice()])?;
            Ok(())
        })
    }

    pub(super) fn validate_import_on(
        &self,
        db: &rusqlite::Connection,
        previous: i64,
        cursor: i64,
    ) -> Result<(), LogError> {
        if cursor <= previous || cursor > MAX_CURSOR {
            return Err(LogError::StaleCursor);
        }
        let valid: bool = db
            .prepare_cached(
                "SELECT coalesce((SELECT cursor=?2 FROM office_ingress_checkpoint WHERE scope=?1),
                   ?2=0 AND (SELECT count(*) FROM office_ingress_checkpoint)< ?3)",
            )?
            .query_row(
                params![self.scope.as_slice(), previous, MAX_SCOPES],
                |row| row.get(0),
            )?;
        if !valid {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }

    pub(super) fn advance_on(
        &self,
        db: &rusqlite::Connection,
        previous: i64,
        cursor: i64,
    ) -> Result<(), LogError> {
        let written = if previous == 0 {
            db.prepare_cached(
                "INSERT INTO office_ingress_checkpoint(scope,cursor)
                     SELECT ?1,?2 WHERE (SELECT COUNT(*) FROM office_ingress_checkpoint)< ?3
                     ON CONFLICT(scope) DO NOTHING",
            )?
            .execute(params![self.scope.as_slice(), cursor, MAX_SCOPES])?
        } else {
            db.prepare_cached(
                "UPDATE office_ingress_checkpoint SET cursor=?2 WHERE scope=?1 AND cursor=?3",
            )?
            .execute(params![self.scope.as_slice(), cursor, previous])?
        };
        if written != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        Ok(())
    }
}
