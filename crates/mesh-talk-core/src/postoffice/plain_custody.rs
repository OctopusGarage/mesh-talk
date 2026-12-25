//! Durable plaintext reservations owned by the indexed post office.
//! Authorization and quota metadata stay in the encrypted relay profile.
use crate::eventlog::LogError;
use crate::file::{AnyManifest, verified_ranges::Binding};
use crate::identity::device::DeviceIdentity;
use crate::node::{
    raw_receive_store::{NodeRawReceiveStore, NodeRawReceiveStoreWithManifest},
    session::raw_file::{self, RawReceiveStore},
};
use crate::storage::profile::context::ProfileStorage;
use crate::transport::SecureChannel;
use mesh_talk_protocol::plain_custody::{Frame, Grant, Withdrawal};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::TcpStream;

use super::{IndexedPostOffice, federation::IndexedRelayError};

const SCHEMA: &str = "
CREATE TABLE relay_plain_custody(id BLOB PRIMARY KEY CHECK(length(id)=32), body BLOB NOT NULL REFERENCES relay_plain_custody_bodies(id), file BLOB NOT NULL CHECK(length(file)=32), manifest_digest BLOB NOT NULL CHECK(length(manifest_digest)=32), recipient BLOB NOT NULL CHECK(length(recipient)=32), expiry INTEGER NOT NULL, grant BLOB NOT NULL) WITHOUT ROWID;
CREATE INDEX relay_plain_custody_expiry ON relay_plain_custody(expiry,id);
CREATE INDEX relay_plain_custody_recipient ON relay_plain_custody(file,recipient,manifest_digest,expiry,id);
CREATE TABLE relay_plain_custody_bodies(id BLOB PRIMARY KEY CHECK(length(id)=32), cost INTEGER NOT NULL CHECK(cost>=0), ready INTEGER NOT NULL CHECK(ready IN (0,1)), refs INTEGER NOT NULL CHECK(refs>0)) WITHOUT ROWID;
CREATE TABLE relay_plain_custody_usage(singleton INTEGER PRIMARY KEY CHECK(singleton=1), reserved INTEGER NOT NULL CHECK(reserved>=0), leases INTEGER NOT NULL CHECK(leases>=0));
";
const WITHDRAWALS: &str = "
CREATE TABLE relay_plain_custody_revokers(grant_id BLOB PRIMARY KEY REFERENCES relay_plain_custody(id) ON DELETE CASCADE, account BLOB NOT NULL CHECK(length(account)=32), file BLOB NOT NULL CHECK(length(file)=32)) WITHOUT ROWID;
CREATE INDEX relay_plain_custody_revoker ON relay_plain_custody_revokers(account,file,grant_id);
CREATE TABLE relay_plain_withdrawals(account BLOB NOT NULL CHECK(length(account)=32), file BLOB NOT NULL CHECK(length(file)=32), expiry INTEGER NOT NULL, PRIMARY KEY(account,file)) WITHOUT ROWID;
CREATE INDEX relay_plain_withdrawal_expiry ON relay_plain_withdrawals(expiry,account,file);
";
const EXPIRED_PAGE: i64 = 16;
const MAX_LEASES: i64 = 1024;
const MAX_BYTES: i64 = super::MAX_RELAY_BYTES as i64;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const MAX_AGE_MS: u64 = super::MAX_RELAY_AGE.as_secs() * 1000;

pub(super) fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

/// A shared relay may cache signed whole chunks even when it cannot hold
/// the entire payload. Keep a full index so existing replica readers still
/// verify the original author. Leave room for other transfers and control I/O.
struct PrefixBudget {
    index: u64,
    chunk: u64,
    disk: u64,
}
impl PrefixBudget {
    fn charge(&self, cost: u64, free: u64) -> Option<u64> {
        let available = free.min(self.disk);
        if cost <= available {
            return Some(cost);
        }
        let body = available.checked_sub(self.index)?.min(MAX_BYTES as u64 / 8);
        let chunks = body.checked_div(self.chunk)?;
        (chunks != 0).then_some(self.index + chunks * self.chunk)
    }
}

pub(super) struct PlainCustody {
    profile: Arc<ProfileStorage>,
    active: Mutex<HashMap<[u8; 32], ActiveBody>>,
}

#[derive(Default)]
struct ActiveBody {
    writing: bool,
    readers: usize,
    scopes: HashMap<WithdrawalScope, Weak<AtomicBool>>,
}

type WithdrawalScope = ([u8; 32], [u8; 32]);

pub(super) struct FileLease<'a> {
    owner: &'a PlainCustody,
    id: [u8; 32],
    uploading: bool,
    cancelled: Arc<AtomicBool>,
}

impl Drop for FileLease<'_> {
    fn drop(&mut self) {
        let mut active = self.owner.active.lock().expect("plain custody claims lock");
        let state = active.get_mut(&self.id).expect("existing custody claim");
        if self.uploading {
            state.writing = false;
        } else {
            state.readers -= 1;
        }
        if !state.writing && state.readers == 0 {
            active.remove(&self.id);
        }
    }
}

impl PlainCustody {
    pub(super) fn open(profile: Arc<ProfileStorage>) -> Result<Self, LogError> {
        let db = profile.database();
        let initialized: bool = db.read(|connection| {
            Ok(connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='relay_plain_custody')",
                [],
                |r| r.get(0),
            )?)
        })?;
        if !initialized {
            db.transaction(|connection| {
                connection.execute_batch(SCHEMA)?;
                connection.execute("INSERT INTO relay_plain_custody_usage VALUES(1,0,0)", [])?;
                Ok(())
            })?;
        }
        db.transaction(|connection| {
            let known: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='relay_plain_withdrawals')",
                [],
                |row| row.get(0),
            )?;
            if !known {
                connection.execute_batch(WITHDRAWALS)?;
            }
            crate::storage::profile::manifest::validate_ddl(connection, SCHEMA)?;
            crate::storage::profile::manifest::validate_ddl(connection, WITHDRAWALS)
        })?;
        Ok(Self {
            profile,
            active: Mutex::new(HashMap::new()),
        })
    }

    pub(super) fn directory(&self, grant: &Grant) -> PathBuf {
        self.body_directory(&body_id(grant))
    }

    fn body_directory(&self, id: &[u8; 32]) -> PathBuf {
        self.profile
            .database()
            .storage_path()
            .with_extension("plain-custody")
            .join(hex::encode(id))
    }

    pub(crate) fn reserved_on(connection: &rusqlite::Connection) -> Result<u64, LogError> {
        let reserved: i64 = connection
            .prepare_cached("SELECT reserved FROM relay_plain_custody_usage WHERE singleton=1")?
            .query_row([], |row| row.get(0))?;
        u64::try_from(reserved).map_err(|_| LogError::RelayMailboxUnavailable)
    }

    #[cfg(test)]
    fn reserve(
        &self,
        grant: &Grant,
        cost: u64,
        now: u64,
        allow_new: bool,
    ) -> Result<bool, LogError> {
        self.reserve_body(grant, cost, now, allow_new, None)
            .map(|(ready, _)| ready)
    }

    // Existing reservations keep their exact charge across retries and shared
    // grants. Never infer complete custody from a filled prefix.
    fn reserve_body(
        &self,
        grant: &Grant,
        cost: u64,
        now: u64,
        allow_new: bool,
        partial: Option<PrefixBudget>,
    ) -> Result<(bool, u64), LogError> {
        let cost = i64::try_from(cost).map_err(|_| LogError::RelayEventTooLarge)?;
        let expiry =
            i64::try_from(grant.expires_at_ms).map_err(|_| LogError::RelayMailboxUnavailable)?;
        let id = grant.id();
        let body = body_id(grant);
        let grant_bytes =
            mesh_talk_protocol::plain_custody::encode(&Frame::Reserve(Box::new(grant.clone())))
                .ok_or(LogError::RelayEventTooLarge)?;
        let repository = self.profile.events()?;
        self.profile.database().transaction(|connection| {
            if Self::revoked_on(connection, grant, now)? {
                return Err(LogError::RelayMailboxUnavailable);
            }
            if let Some((encoded, ready, stored)) = connection.query_row(
                "SELECT g.grant,b.ready,b.cost FROM relay_plain_custody g JOIN relay_plain_custody_bodies b ON b.id=g.body WHERE g.id=?1",
                [id.as_slice()],
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, bool>(1)?,row.get::<_,i64>(2)?)),
            ).optional()? {
                if encoded != grant_bytes {
                    return Err(LogError::RelayMailboxUnavailable);
                }
                return Ok((ready,u64::try_from(stored).map_err(|_|LogError::RelayMailboxUnavailable)?));
            }
            if !allow_new {
                return Err(LogError::RelayMailboxUnavailable);
            }
            let existing = connection.query_row(
                "SELECT cost,ready FROM relay_plain_custody_bodies WHERE id=?1",
                [body.as_slice()],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
            ).optional()?;
            let ciphertext = repository.domain_charge_on(connection)?.estimated_bytes;
            let budget = (super::INDEXED_RELAY_BYTES as u64)
                .saturating_sub(ciphertext)
                .min(MAX_BYTES as u64) as i64;
            let cost = match (existing,partial) {
                (Some((stored,_)),limit) if stored == cost || limit.is_some() && stored < cost => stored,
                (Some(_),_) => return Err(LogError::RelayMailboxUnavailable),
                (None,Some(limit)) => {
                    let free = (budget.max(0) as u64).saturating_sub(Self::reserved_on(connection)?);
                    limit.charge(cost as u64, free).ok_or(LogError::RelayCapacityUnavailable)? as i64
                }
                (None,None) => cost,
            };
            let additional = if existing.is_some() { 0 } else { cost };
            let admitted = connection.execute(
                "UPDATE relay_plain_custody_usage SET reserved=reserved+?1,leases=leases+1 WHERE singleton=1 AND (?1=0 OR reserved<=?2) AND leases<?3",
                params![additional, budget.saturating_sub(additional), MAX_LEASES],
            )?;
            if admitted == 0 {
                return Err(LogError::RelayCapacityUnavailable);
            }
            connection.execute(
                "INSERT INTO relay_plain_custody_bodies VALUES(?1,?2,0,1) ON CONFLICT(id) DO UPDATE SET refs=refs+1",
                params![body.as_slice(), cost],
            )?;
            connection.execute(
                "INSERT INTO relay_plain_custody(id,body,file,manifest_digest,recipient,expiry,grant) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![id.as_slice(), body.as_slice(), grant.file.as_slice(), grant.manifest_digest().as_slice(), grant.recipient.ed25519_pub.as_slice(), expiry, grant_bytes],
            )?;
            connection.execute(
                "INSERT INTO relay_plain_custody_revokers VALUES(?1,?2,?3)",
                params![id.as_slice(), grant.revoker.as_slice(), grant.file.as_slice()],
            )?;
            Ok((existing.is_some_and(|(_, ready)| ready), cost as u64))
        })
    }

    fn revoked_on(
        connection: &rusqlite::Connection,
        grant: &Grant,
        now: u64,
    ) -> Result<bool, LogError> {
        let now = i64::try_from(now).map_err(|_| LogError::RelayMailboxUnavailable)?;
        Ok(connection.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM relay_plain_withdrawals WHERE account=?1 AND file=?2 AND expiry>?3)",
        )?.query_row(params![grant.revoker.as_slice(), grant.file.as_slice(), now], |row| row.get(0))?)
    }

    fn withdraw(&self, notice: &Withdrawal) -> Result<(), LogError> {
        let expires =
            i64::try_from(notice.expires_at_ms).map_err(|_| LogError::RelayMailboxUnavailable)?;
        self.profile.database().transaction(|connection| {
            let last_grant: Option<i64> = connection.prepare_cached(
                "SELECT max(g.expiry) FROM relay_plain_custody_revokers r JOIN relay_plain_custody g ON r.grant_id=g.id WHERE r.account=?1 AND r.file=?2",
            )?.query_row(params![notice.account.as_slice(), notice.file.as_slice()], |row| row.get(0))?;
            let retain_until = last_grant.map_or(expires, |expiry| expiry.max(expires));
            let updated = connection.execute(
                "INSERT INTO relay_plain_withdrawals(account,file,expiry) SELECT ?1,?2,?3 WHERE EXISTS(SELECT 1 FROM relay_plain_withdrawals WHERE account=?1 AND file=?2) OR (SELECT count(*) FROM relay_plain_withdrawals)< ?4 ON CONFLICT(account,file) DO UPDATE SET expiry=max(expiry,excluded.expiry)",
                params![notice.account.as_slice(), notice.file.as_slice(), retain_until, MAX_LEASES],
            )?;
            if updated == 0 {
                return Err(LogError::RelayCapacityUnavailable);
            }
            // Explicitly revoked grants are immediately eligible for the existing
            // reclaimer. Natural expirations retain the daily sweep cutoff.
            connection.execute(
                "UPDATE relay_plain_custody SET expiry=0 WHERE id IN (SELECT grant_id FROM relay_plain_custody_revokers WHERE account=?1 AND file=?2) AND expiry>0",
                params![notice.account.as_slice(), notice.file.as_slice()],
            )?;
            Ok(())
        })?;
        let scope = (notice.account, notice.file);
        for body in self
            .active
            .lock()
            .expect("plain custody claims lock")
            .values()
        {
            if let Some(cancelled) = body.scopes.get(&scope).and_then(Weak::upgrade) {
                cancelled.store(true, Ordering::Release);
            }
        }
        Ok(())
    }

    fn is_current(&self, grant: &Grant) -> bool {
        let now = unix_ms();
        now < grant.expires_at_ms
            && self
                .profile
                .database()
                .read(|connection| Self::revoked_on(connection, grant, now))
                .is_ok_and(|revoked| !revoked)
    }

    pub(super) fn claim(&self, grant: &Grant, uploading: bool) -> Option<FileLease<'_>> {
        let id = body_id(grant);
        let mut active = self.active.lock().expect("plain custody claims lock");
        let lanes = active
            .values()
            .map(|state| state.readers + usize::from(state.writing))
            .sum::<usize>();
        if lanes >= 8 {
            return None;
        }
        let state = active.entry(id).or_default();
        if uploading && state.writing {
            return None;
        }
        if uploading {
            state.writing = true;
        } else {
            state.readers += 1;
        }
        let scope = (grant.revoker, grant.file);
        state.scopes.retain(|_, flag| flag.strong_count() != 0);
        let cancelled = state
            .scopes
            .get(&scope)
            .and_then(Weak::upgrade)
            .unwrap_or_else(|| {
                let flag = Arc::new(AtomicBool::new(false));
                state.scopes.insert(scope, Arc::downgrade(&flag));
                flag
            });
        Some(FileLease {
            owner: self,
            id,
            uploading,
            cancelled,
        })
    }

    pub(super) fn mark_ready(&self, grant: &Grant, now_ms: u64) -> Result<(), LogError> {
        let now = i64::try_from(now_ms).map_err(|_| LogError::RelayMailboxUnavailable)?;
        self.profile.database().transaction(|connection| {
            let updated = connection.execute(
                "UPDATE relay_plain_custody_bodies SET ready=1 WHERE id=(SELECT body FROM relay_plain_custody WHERE id=?1 AND expiry>?2)",
                params![grant.id().as_slice(), now],
            )?;
            if updated != 1 {
                return Err(LogError::RelayMailboxUnavailable);
            }
            Ok(())
        })
    }

    pub(super) fn lookup(
        &self,
        file: [u8; 32],
        manifest_digest: [u8; 32],
        reader: &[u8; 32],
        now_ms: u64,
    ) -> Result<Option<Grant>, LogError> {
        let now = i64::try_from(now_ms).map_err(|_| LogError::RelayMailboxUnavailable)?;
        self.profile.database().read(|connection| {
            let encoded: Option<Vec<u8>> = connection.query_row(
                "SELECT g.grant FROM relay_plain_custody g JOIN relay_plain_custody_bodies b ON b.id=g.body JOIN relay_plain_custody_revokers r ON r.grant_id=g.id WHERE g.file=?1 AND g.recipient=?2 AND g.manifest_digest=?3 AND g.expiry>?4 ORDER BY b.ready DESC,g.expiry DESC,g.id LIMIT 1",
                params![file.as_slice(), reader.as_slice(), manifest_digest.as_slice(), now],
                |row| row.get(0),
            ).optional()?;
            match encoded.as_deref().map(mesh_talk_protocol::plain_custody::decode) {
                None => Ok(None),
                Some(Some(Frame::Reserve(grant))) => Ok(Some(*grant)),
                _ => Err(LogError::RelayMailboxUnavailable),
            }
        })
    }

    pub(super) fn maintain(&self, now_ms: u64) -> Result<Option<u64>, LogError> {
        let sweep_ms = super::custody_sweep_cutoff(now_ms / 1000) * 1000;
        let sweep = i64::try_from(sweep_ms).map_err(|_| LogError::RelayMailboxUnavailable)?;
        let now = i64::try_from(now_ms).map_err(|_| LogError::RelayMailboxUnavailable)?;
        let expired = self.profile.database().read(|connection| {
            let mut query = connection.prepare_cached(
                "SELECT id,body FROM relay_plain_custody WHERE expiry<=?1 ORDER BY expiry,id LIMIT ?2",
            )?;
            let rows = query.query_map(params![sweep, EXPIRED_PAGE], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (id, body) in expired {
            let body: [u8; 32] = body
                .try_into()
                .map_err(|_| LogError::RelayMailboxUnavailable)?;
            let active = self.active.lock().expect("plain custody claims lock");
            if active.contains_key(&body) {
                continue;
            }
            self.profile.database().transaction(|connection| {
                if connection.execute("DELETE FROM relay_plain_custody WHERE id=?1", [id.as_slice()])? != 1 {
                    return Ok(());
                }
                let (cost, refs): (i64, i64) = connection.query_row(
                    "SELECT cost,refs FROM relay_plain_custody_bodies WHERE id=?1",
                    [body.as_slice()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                let refund = if refs == 1 {
                    match std::fs::remove_dir_all(self.body_directory(&body)) {
                        Ok(()) => {}
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error.into()),
                    }
                    connection.execute("DELETE FROM relay_plain_custody_bodies WHERE id=?1", [body.as_slice()])?;
                    cost
                } else {
                    connection.execute("UPDATE relay_plain_custody_bodies SET refs=refs-1 WHERE id=?1", [body.as_slice()])?;
                    0
                };
                connection.execute(
                    "UPDATE relay_plain_custody_usage SET reserved=reserved-?1,leases=leases-1 WHERE singleton=1",
                    [refund],
                )?;
                Ok(())
            })?;
        }
        let next_withdrawal: Option<i64> = self.profile.database().read(|connection| {
            Ok(connection.query_row(
                "SELECT expiry FROM relay_plain_withdrawals ORDER BY expiry,account,file LIMIT 1",
                [], |row| row.get(0),
            ).optional()?)
        })?;
        if next_withdrawal.is_some_and(|deadline| deadline <= now) {
            self.profile.database().transaction(|connection| {
                connection.execute(
                    "DELETE FROM relay_plain_withdrawals WHERE (account,file) IN (SELECT account,file FROM relay_plain_withdrawals WHERE expiry<=?1 ORDER BY expiry,account,file LIMIT ?2)",
                    params![now, EXPIRED_PAGE],
                )?;
                Ok(())
            })?;
        }
        self.profile.database().read(|connection| {
            let deadline: Option<i64> = connection
                .query_row(
                    "SELECT expiry FROM relay_plain_custody ORDER BY expiry,id LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            let deadline = deadline
                .map(|expiry| {
                    let expiry =
                        u64::try_from(expiry).map_err(|_| LogError::RelayMailboxUnavailable)?;
                    let sweep = super::custody_sweep_at(expiry.div_ceil(1000)) * 1000;
                    i64::try_from(sweep).map_err(|_| LogError::RelayMailboxUnavailable)
                })
                .transpose()?;
            // An expiring upload can still own its file handles during cancellation.
            [deadline, next_withdrawal]
                .into_iter()
                .flatten()
                .min()
                .map(|expiry| {
                    u64::try_from(expiry)
                        .map(|expiry| expiry.max(now_ms.saturating_add(1000)))
                        .map_err(|_| LogError::RelayMailboxUnavailable)
                })
                .transpose()
        })
    }
}

fn body_id(grant: &Grant) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"mesh-talk/post-office/plain-body/v1\0");
    hash.update(grant.publisher.ed25519_pub);
    hash.update(grant.publisher.x25519_pub);
    hash.update(grant.file);
    hash.update(&grant.manifest);
    hash.finalize().into()
}

pub(super) async fn serve(
    office: &IndexedPostOffice,
    channel: &mut SecureChannel<TcpStream>,
    identity: &DeviceIdentity,
    first: &[u8],
) -> Result<(), IndexedRelayError> {
    use mesh_talk_protocol::plain_custody::decode;
    let custody = &office.state.plain;
    let relay = identity.public();
    let peer = channel.peer_identity().clone();
    let now = unix_ms();
    let request = decode(first).ok_or_else(|| "invalid plaintext custody control".to_string())?;
    if let Frame::Withdraw(notice) = &request {
        if !notice.verify(now, MAX_AGE_MS) {
            return send(channel, &Frame::Unavailable).await;
        }
        custody.withdraw(notice)?;
        office.state.notify_plain_custody_work();
        return send(channel, &Frame::Withdrawn).await;
    }
    let (grant, uploading) = match request {
        Frame::Reserve(grant) if grant.publisher == peer => (*grant, true),
        Frame::Fetch {
            file,
            manifest_digest,
        } => {
            let Some(grant) = custody.lookup(file, manifest_digest, &peer.ed25519_pub, now)? else {
                return send(channel, &Frame::Unavailable).await;
            };
            if grant.recipient != peer {
                return send(channel, &Frame::Unavailable).await;
            }
            (grant, false)
        }
        _ => return send(channel, &Frame::Unavailable).await,
    };
    let Some((manifest, cost)) =
        manifest_for(&grant).filter(|_| grant.verify(&relay, now, MAX_AGE_MS))
    else {
        return send(channel, &Frame::Unavailable).await;
    };
    let Some(_claim) = custody.claim(&grant, uploading) else {
        return send(channel, &Frame::Unavailable).await;
    };
    let directory = custody.directory(&grant);
    if !custody.is_current(&grant) {
        return send(channel, &Frame::Unavailable).await;
    }
    let cancelled = _claim.cancelled.clone();
    let expiry = grant.expires_at_ms;
    channel.set_io_admission(
        Arc::new(tokio::sync::RwLock::new(())),
        Arc::new(move || unix_ms() < expiry && !cancelled.load(Ordering::Acquire)),
    );
    let current = || unix_ms() < expiry && !_claim.cancelled.load(Ordering::Acquire);
    if !uploading {
        if let Ok((body, index)) = NodeRawReceiveStore::open_replica_in(&directory, &manifest) {
            send(channel, &Frame::Admitted).await?;
            raw_file::send_from_replica(channel, &manifest, &body, &index, current).await?;
        } else if let Ok(partial) = NodeRawReceiveStore::open_partial_in(&directory, &manifest) {
            send(channel, &Frame::Admitted).await?;
            raw_file::send_partial_replica(
                channel,
                &manifest,
                &partial.body,
                &partial.index,
                &partial.available,
                current,
            )
            .await?;
        } else {
            send(channel, &Frame::Unavailable).await?;
        }
        return Ok(());
    }
    let max_age = super::attachment_relay_age(manifest.size()).as_secs() * 1000;
    let allow_new = grant.expires_at_ms <= now.saturating_add(max_age);
    // An exact reservation admitted before the policy update can still finish
    // under its signed original expiry. New reservations use the current cap.
    let index = cost - manifest.size();
    let Some(parent) = custody
        .profile
        .database()
        .storage_path()
        .parent()
        .map(PathBuf::from)
    else {
        return send(channel, &Frame::Unavailable).await;
    };
    let budget = PrefixBudget {
        index,
        chunk: u64::from(manifest.chunk_size().unwrap_or_default()),
        disk: crate::storage::space::available_bytes(&parent)
            .map_err(LogError::from)?
            .saturating_sub(4 << 20),
    };
    let body_bytes = match custody.reserve_body(&grant, cost, now, allow_new, Some(budget)) {
        Ok((true, stored)) if stored == cost => {
            office.state.notify_plain_custody_work();
            let frame = if NodeRawReceiveStore::open_replica_in(&directory, &manifest).is_ok() {
                Frame::Held
            } else {
                Frame::Unavailable
            };
            return send(channel, &frame).await;
        }
        Ok((false, stored)) if stored >= index && stored <= cost => {
            office.state.notify_plain_custody_work();
            stored - index
        }
        Ok(_) => return send(channel, &Frame::Unavailable).await,
        Err(
            LogError::RelayCapacityUnavailable
            | LogError::RelayEventTooLarge
            | LogError::RelayMailboxUnavailable,
        ) => {
            return send(channel, &Frame::Unavailable).await;
        }
        Err(error) => return Err(error.into()),
    };
    std::fs::create_dir_all(&directory).map_err(LogError::from)?;
    crate::node::media_store::sync_parent(&directory).map_err(LogError::from)?;
    if let Some(parent) = directory.parent() {
        crate::node::media_store::sync_parent(parent).map_err(LogError::from)?;
    }
    send(channel, &Frame::Admitted).await?;
    let preface = tokio::time::timeout(CONTROL_TIMEOUT, channel.recv())
        .await
        .map_err(|_| "plaintext custody offer deadline exceeded".to_string())??;
    let file = manifest.file_conv();
    let commit = |store: &NodeRawReceiveStore, file| {
        if !current() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        store.finalize(file)?;
        custody
            .mark_ready(&grant, unix_ms())
            .map_err(io::Error::other)
    };
    let store = NodeRawReceiveStoreWithManifest::in_directory(&directory, manifest)
        .with_body_limit(body_bytes)
        .with_commit(&commit);
    raw_file::receive_preluded(channel, &store, file, &preface, current, || {}).await?;
    Ok(())
}

fn manifest_for(grant: &Grant) -> Option<(AnyManifest, u64)> {
    let manifest = crate::node::files::validated_manifest(&grant.manifest)?;
    if !manifest.uses_verified_ranges()
        || manifest.file_conv().as_bytes() != &grant.file
        || manifest.protection().is_some()
        || manifest.snapshot_layout().is_some()
    {
        return None;
    }
    let index = Binding::from_manifest(&manifest)?;
    let expires_at_ms = crate::expiry::split(&grant.manifest)?.0;
    if expires_at_ms.is_some_and(|expiry| grant.expires_at_ms > expiry) {
        return None;
    }
    let cost = manifest.size().checked_add(index.index_bytes())?;
    Some((manifest, cost))
}

async fn send(
    channel: &mut SecureChannel<TcpStream>,
    frame: &Frame,
) -> Result<(), IndexedRelayError> {
    let bytes = mesh_talk_protocol::plain_custody::encode(frame)
        .ok_or_else(|| "plaintext custody control encoding failed".to_string())?;
    tokio::time::timeout(CONTROL_TIMEOUT, channel.send(&bytes))
        .await
        .map_err(|_| "plaintext custody control deadline exceeded".to_string())??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::postoffice::storage::role::{IndexedRelayState, RelayAdmission};
    use crate::storage::profile::ProfileStorageLease;
    use mesh_talk_protocol::mailbox::capacity::FileCapacity;

    #[test]
    fn prefix_budget_respects_index_disk_quota_and_chunk_boundaries() {
        let budget = PrefixBudget {
            index: 128,
            chunk: 4096,
            disk: 128 + 3 * 4096 + 10,
        };
        assert_eq!(budget.charge(1024, 1024), Some(1024));
        assert_eq!(budget.charge(1 << 30, 128 + 4095), None);
        assert_eq!(budget.charge(1 << 30, 128 + 8193), Some(128 + 8192));
        assert_eq!(budget.charge(1 << 30, 1 << 30), Some(128 + 3 * 4096));
        assert_eq!(budget.charge(1 << 30, 1), None);
    }

    #[test]
    fn custody_shares_capacity_but_checks_each_recipient_and_lifetime() {
        let directory = tempfile::tempdir().unwrap();
        let relay = DeviceIdentity::generate();
        let profile = ProfileStorage::open_relay(
            ProfileStorageLease::acquire(directory.path()).unwrap(),
            &relay.public(),
            &directory.path().join("relay.log"),
            "pw",
            1,
        )
        .unwrap();
        let custody = PlainCustody::open(profile.clone()).unwrap();
        let relay_state =
            IndexedRelayState::from_profile(profile, RelayAdmission::OpaqueOnly).unwrap();
        let publisher = DeviceIdentity::generate();
        let account = crate::identity::account::Account::generate();
        let first = DeviceIdentity::generate().public();
        let second = DeviceIdentity::generate().public();
        let file = [7; 32];
        let issue = |recipient, expiry| {
            Grant::issue(
                &publisher,
                &account,
                recipient,
                relay.public(),
                file,
                vec![8],
                expiry,
            )
            .unwrap()
        };
        let day = 86_400_000;
        // A partial body consumes one shared charge through retry, a second
        // recipient, and expiry. Neither grant is a complete custody receipt.
        let partial = issue(first.clone(), 60);
        let shared = issue(second.clone(), 65);
        for offer in [&partial, &partial, &shared] {
            let limited = PrefixBudget {
                index: 128,
                chunk: 4096,
                disk: 128 + 8193,
            };
            assert_eq!(
                custody
                    .reserve_body(offer, MAX_BYTES as u64 + 1, 50, true, Some(limited))
                    .unwrap(),
                (false, 128 + 8192)
            );
            assert_eq!(
                custody
                    .profile
                    .database()
                    .transaction(|db| PlainCustody::reserved_on(db))
                    .unwrap(),
                128 + 8192
            );
        }
        assert_eq!(custody.maintain(80).unwrap(), Some(day));
        custody.maintain(day).unwrap();
        assert_eq!(
            custody
                .profile
                .database()
                .transaction(|db| PlainCustody::reserved_on(db))
                .unwrap(),
            0
        );
        let grant = issue(first.clone(), 100);
        let other = issue(second.clone(), day + 200);
        let cost = MAX_BYTES as u64;
        assert_eq!(
            relay_state
                .file_capacity(crate::postoffice::INDEXED_RELAY_BYTES as u64 + 1)
                .unwrap(),
            FileCapacity::Partial
        );
        assert!(matches!(
            custody.reserve(&grant, cost, 90, false),
            Err(LogError::RelayMailboxUnavailable)
        ));
        assert!(!custody.reserve(&grant, cost, 90, true).unwrap());
        assert!(!custody.reserve(&grant, cost, 90, false).unwrap());
        assert_eq!(
            relay_state.file_capacity(1).unwrap(),
            if crate::postoffice::INDEXED_RELAY_BYTES as u64 > cost {
                FileCapacity::Entire
            } else {
                FileCapacity::Unavailable
            }
        );
        assert!(
            custody
                .lookup(file, grant.manifest_digest(), &first.ed25519_pub, 90)
                .unwrap()
                .is_some()
        );
        assert!(!custody.directory(&grant).exists());
        custody.mark_ready(&grant, 90).unwrap();
        assert!(custody.reserve(&other, cost, 90, true).unwrap());
        assert_eq!(custody.directory(&grant), custody.directory(&other));
        assert_eq!(
            custody
                .lookup(file, grant.manifest_digest(), &first.ed25519_pub, 90)
                .unwrap(),
            Some(grant.clone())
        );
        assert_eq!(
            custody
                .lookup(file, other.manifest_digest(), &second.ed25519_pub, 90)
                .unwrap(),
            Some(other.clone())
        );
        assert!(
            custody
                .lookup(file, [0; 32], &second.ed25519_pub, 90)
                .unwrap()
                .is_none()
        );
        let distinct = Grant::issue(
            &publisher,
            &account,
            first.clone(),
            relay.public(),
            [70; 32],
            vec![9],
            2 * day + 300,
        )
        .unwrap();
        assert!(matches!(
            custody.reserve(&distinct, 1, 90, true),
            Err(LogError::RelayCapacityUnavailable)
        ));
        let held = custody.claim(&other, false).unwrap();
        assert!(custody.claim(&grant, false).is_some());
        let writer = custody.claim(&grant, true).unwrap();
        assert!(custody.claim(&other, true).is_none());
        assert_eq!(custody.maintain(110).unwrap(), Some(day));
        custody.maintain(day).unwrap();
        assert!(
            custody
                .lookup(file, grant.manifest_digest(), &first.ed25519_pub, 110)
                .unwrap()
                .is_none()
        );
        drop(held);
        drop(writer);
        assert_eq!(custody.maintain(day + 120).unwrap(), Some(2 * day));
        assert!(matches!(
            custody.reserve(&distinct, 1, day + 120, true),
            Err(LogError::RelayCapacityUnavailable)
        ));
        custody.maintain(2 * day).unwrap();
        assert!(
            !custody
                .reserve(&distinct, cost, 2 * day + 210, true)
                .unwrap()
        );
        assert!(custody.claim(&distinct, true).is_some());
        custody.mark_ready(&distinct, 2 * day + 210).unwrap();
        let active = custody.claim(&distinct, false).unwrap();
        let unrelated = crate::identity::account::Account::generate();
        let wrong_authority = Withdrawal::issue(&unrelated, distinct.file, distinct.expires_at_ms);
        custody.withdraw(&wrong_authority).unwrap();
        assert_eq!(
            custody
                .lookup(
                    distinct.file,
                    distinct.manifest_digest(),
                    &first.ed25519_pub,
                    2 * day + 219
                )
                .unwrap(),
            Some(distinct.clone()),
        );
        let notice = Withdrawal::issue(&account, distinct.file, distinct.expires_at_ms);
        custody.withdraw(&notice).unwrap();
        assert!(active.cancelled.load(Ordering::Acquire));
        assert!(
            custody
                .lookup(
                    distinct.file,
                    distinct.manifest_digest(),
                    &first.ed25519_pub,
                    2 * day + 221
                )
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            custody.reserve(&distinct, cost, 2 * day + 221, true),
            Err(LogError::RelayMailboxUnavailable)
        ));
        let body = custody.directory(&distinct);
        std::fs::create_dir_all(&body).unwrap();
        custody.maintain(2 * day + 221).unwrap();
        assert!(
            body.is_dir(),
            "an active reader still owns the revoked body"
        );
        drop(active);
        custody.maintain(2 * day + 222).unwrap();
        assert!(
            !body.exists(),
            "explicit revocation reclaims storage before the daily sweep"
        );
    }
}
