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
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

mod author;
mod carry;
pub(super) mod discussion;
pub(super) mod favorites;
mod media;
pub(in crate::node) mod moments;
mod reader;
mod replica;
mod workspace;
pub use replica::NearbyConflict;
mod signing;
pub(super) use signing::{attest_account_original, verify_forum_body};
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, LogError>;
pub use super::direct_service::DirectScope as ForumSharingScope;

pub(crate) struct ForumStore {
    storage: Arc<ProfileStorage>,
    account: [u8; 32],
    device: [u8; 32],
    ready: AtomicBool,
    relay_epoch: Mutex<u64>,
    selective_paused: AtomicBool,
    // Only modified inside the serialized profile writer. Notify readers
    // outside the transaction, after a successful commit.
    discussion_dirty: AtomicBool,
    export_dirty: AtomicBool,
    pub(in crate::node) selective_work: tokio::sync::Notify,
    pub(in crate::node) discussion_views: tokio::sync::watch::Sender<()>,
}

#[derive(Debug, Clone)]
pub struct ForumEntry {
    pub carry_ticket: Option<[u8; 16]>,
    pub carrier: Option<String>,
    pub carry: Option<bool>,
    pub markdown: bool,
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
            // A pre-restart desktop review must never identify a new selection.
            relay_epoch: Mutex::new(uuid::Uuid::new_v4().as_u128() as u64),
            selective_paused: AtomicBool::new(false),
            discussion_dirty: AtomicBool::new(false),
            export_dirty: AtomicBool::new(false),
            selective_work: Default::default(),
            discussion_views: tokio::sync::watch::channel(()).0,
        }
    }

    fn initialize(&self) -> Result<()> {
        if self.ready.load(Ordering::Acquire) {
            return Ok(());
        }
        self.storage.database().transaction(|tx| {
            self.storage.check_participant_account_on(tx)?;
            let migrate = !tx.table_exists(None, "nearby_forum_legacy")?;
            let migrate_carry = !tx.table_exists(None, "nearby_forum_relay")?;
            tx.execute_batch(include_str!("forum_store/schema.sql"))?;
            if migrate {
                tx.execute(
                    "INSERT INTO nearby_forum_legacy(account,device,id)
                     SELECT account,device,id FROM nearby_forum_original",
                    [],
                )?;
            }
            tx.execute_batch(include_str!("forum_store/discussion/schema.sql"))?;
            tx.execute_batch(include_str!("forum_store/discussion/selective/schema.sql"))?;
            reader::migrate_authors(tx)?;
            media::initialize(tx)?;
            tx.execute_batch(include_str!("forum_store/relay.sql"))?;
            if migrate_carry {
                tx.execute(
                    "INSERT INTO nearby_forum_relay(account,device,author,id)
                    SELECT account,device,author,id FROM nearby_forum_carry WHERE author<>account",
                    [],
                )?;
            }
            // Old builds tracked only a mutable permission and an enabled bit.
            // Never infer the reviewed version, including after a downgrade.
            let paused = tx.execute(
                "UPDATE nearby_forum_carry SET enabled=0 WHERE account=?1 AND device=?2
                AND author<>account AND enabled=1",
                params![self.account, self.device],
            )?;
            if paused > 0 {
                tx.execute(carry::TRIM, params![self.account, self.device])?;
            }
            workspace::initialize(tx)?;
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
        let (value, changed, exports) = self.storage.database().transaction(|db| {
            self.storage.check_participant_account_on(db)?;
            self.discussion_dirty.store(false, Ordering::Relaxed);
            self.export_dirty.store(false, Ordering::Relaxed);
            let value = f(db)?;
            Ok((
                value,
                self.discussion_dirty.load(Ordering::Relaxed),
                self.export_dirty.load(Ordering::Relaxed),
            ))
        })?;
        if exports {
            self.selective_work.notify_one();
        }
        if changed {
            self.discussion_views.send_replace(());
        }
        Ok(value)
    }

    pub(crate) fn sharing_scope(&self) -> Result<ForumSharingScope> {
        self.read(|db| {
            let (enabled, routed) = db
                .query_row(
                    "SELECT enabled, EXISTS(SELECT 1 FROM nearby_forum_routed_sharing
                     WHERE account=?1 AND device=?2)
                 FROM nearby_forum_sharing WHERE account=?1 AND device=?2",
                    params![self.account, self.device],
                    |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?)),
                )
                .optional()?
                .unwrap_or_default();
            Ok(match (enabled, routed) {
                (false, _) => ForumSharingScope::Off,
                (true, false) => ForumSharingScope::Lan,
                (true, true) => ForumSharingScope::AllEligible,
            })
        })
    }

    pub(crate) fn set_sharing_scope(&self, scope: ForumSharingScope) -> Result<()> {
        self.write(|db| {
            self.invalidate_relay();
            db.execute(
                "INSERT INTO nearby_forum_sharing(account, device, enabled) VALUES (?1,?2,?3)
                 ON CONFLICT(account, device) DO UPDATE SET enabled=excluded.enabled",
                params![self.account, self.device, scope != ForumSharingScope::Off],
            )?;
            if scope == ForumSharingScope::AllEligible {
                db.execute(
                    "INSERT OR REPLACE INTO nearby_forum_routed_sharing(account,device) VALUES (?1,?2)",
                    params![self.account, self.device],
                )?;
            }
            Ok(())
        })
    }
}
