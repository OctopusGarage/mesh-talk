//! Author originals and private reader entries in the participant's encrypted DB.
//! All effects check the profile owner inside the same transaction as the write.
use crate::{
    eventlog::LogError,
    identity::{
        account::DeviceCertificate,
        device::{DeviceIdentity, PublicIdentity},
    },
    storage::profile::context::ProfileStorage,
};
use mesh_talk_protocol::forum::ForumSummary;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

mod author;
mod reader;
mod signing;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, LogError>;
pub(crate) struct ForumStore {
    storage: Arc<ProfileStorage>,
    account: [u8; 32],
    device: [u8; 32],
    ready: AtomicBool,
}

#[derive(Debug, Clone)]
pub struct ForumEntry {
    pub summary: ForumSummary,
    pub owned: bool,
    pub body: Option<String>,
    pub body_revision: Option<u64>,
}

fn reject(message: &str) -> LogError {
    LogError::AdmissionRejected(message.into())
}
use super::node::now_millis as now_ms;

fn cache_clock() -> i64 {
    i64::try_from(now_ms()).unwrap_or(i64::MAX)
}
fn encode(summary: &ForumSummary) -> Result<Vec<u8>> {
    bincode::serialize(summary).map_err(|e| LogError::Serialization(e.to_string()))
}
fn decode(bytes: &[u8]) -> Result<ForumSummary> {
    bincode::deserialize(bytes).map_err(|e| LogError::Serialization(e.to_string()))
}

impl ForumStore {
    pub(crate) fn new(storage: Arc<ProfileStorage>, account: [u8; 32], device: [u8; 32]) -> Self {
        Self {
            storage,
            account,
            device,
            ready: AtomicBool::new(false),
        }
    }

    fn initialize(&self) -> Result<()> {
        if self.ready.load(Ordering::Acquire) {
            return Ok(());
        }
        self.storage.database().transaction(|tx| {
            self.storage.check_participant_account_on(tx)?;
            tx.execute_batch(include_str!("forum_store/schema.sql"))?;
            Ok(())
        })?;
        self.ready.store(true, Ordering::Release);
        Ok(())
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.initialize()?;
        self.storage.database().read(|db| {
            self.storage.check_participant_account_on(db)?;
            f(db)
        })
    }
    fn write<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.initialize()?;
        self.storage.database().transaction(|db| {
            self.storage.check_participant_account_on(db)?;
            f(db)
        })
    }

    pub(crate) fn sharing(&self) -> Result<bool> {
        self.read(|db| {
            Ok(db
                .query_row(
                    "SELECT enabled FROM nearby_forum_sharing WHERE account=?1 AND device=?2",
                    params![self.account, self.device],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(false))
        })
    }
    pub(crate) fn set_sharing(&self, enabled: bool) -> Result<()> {
        self.write(|db| {
            db.execute(
                "INSERT INTO nearby_forum_sharing
                 VALUES (?1,?2,?3)
                 ON CONFLICT(account, device)
                 DO UPDATE SET enabled=excluded.enabled",
                params![self.account, self.device, enabled],
            )?;
            Ok(())
        })
    }
}
