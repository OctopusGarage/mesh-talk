//! Durable checkpoints for opaque mail imported by a native connector.
use crate::{eventlog::LogError, storage::profile::context::ProfileStorage};
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;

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
                ) STRICT, WITHOUT ROWID;",
            )?;
            Ok(())
        })?;
        Ok(Self { profile, scope })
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

    /// Call only after the relay has durably ingested the event at this cursor.
    pub fn advance(&self, previous: i64, cursor: i64) -> Result<(), LogError> {
        if cursor <= previous || cursor > MAX_CURSOR {
            return Err(LogError::StaleCursor);
        }
        self.profile.database().transaction(|db| {
            let written = if previous == 0 {
                db.prepare_cached(
                    "INSERT INTO office_ingress_checkpoint(scope,cursor)
                     SELECT ?1,?2 WHERE (SELECT COUNT(*) FROM office_ingress_checkpoint)<64
                     ON CONFLICT(scope) DO NOTHING",
                )?
                .execute(params![self.scope.as_slice(), cursor])?
            } else {
                db.prepare_cached(
                    "UPDATE office_ingress_checkpoint SET cursor=?2 WHERE scope=?1 AND cursor=?3",
                )?
                .execute(params![self.scope.as_slice(), cursor, previous])?
            };
            if written != 1 {
                return Err(LogError::StaleCursor);
            }
            Ok(())
        })
    }
}
