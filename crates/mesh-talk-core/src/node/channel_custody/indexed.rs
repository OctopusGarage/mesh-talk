//! Exact custody observations stay on disk; opening a published source reads no
//! retained records. Positive and negative facts share the same selected key.
use super::{CustodyRecord, MAGIC};
use crate::node::transcript_repository::{CHANNEL_CUSTODY, publication::PublishedHistorySource};
use crate::{
    eventlog::{EventId, LogError},
    storage::{
        profile::{context::ProfileStorage, manifest},
        record_log::EncryptedRecordLog,
    },
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

const SCHEMA: &str = "CREATE TABLE channel_custody_observations(event BLOB NOT NULL CHECK(length(event)=32),peer TEXT NOT NULL,held INTEGER NOT NULL CHECK(held IN(0,1)),PRIMARY KEY(event,peer)) WITHOUT ROWID;";

pub(in crate::node) struct IndexedChannelCustodyStore {
    profile: Arc<ProfileStorage>,
    source: PublishedHistorySource,
    revision: u64,
    #[cfg(test)]
    pub(in crate::node) peer_reads: std::cell::Cell<usize>,
    #[cfg(test)]
    pub(super) replayed_records: usize,
}

/// Owned by a single repair turn. A missing key requires a scalar read;
/// an empty set is a confirmed absence at this revision.
#[derive(Default)]
pub(in crate::node) struct RepairPeerPage {
    revision: u64,
    held: HashMap<EventId, HashSet<String>>,
}

impl RepairPeerPage {
    pub(in crate::node) const WIDTH: usize = 16;
}

type CustodyDecision = ((EventId, String), bool);

impl IndexedChannelCustodyStore {
    pub(in crate::node) fn authenticate_legacy(
        profile: &ProfileStorage,
        path: &Path,
        password: &str,
    ) -> Result<(), LogError> {
        PublishedHistorySource::authenticate_legacy::<CustodyRecord>(
            profile,
            path,
            password,
            CHANNEL_CUSTODY,
            MAGIC,
        )
    }
    pub(in crate::node) fn from_profile(
        profile: Arc<ProfileStorage>,
        path: &Path,
        password: &str,
    ) -> Result<Self, LogError> {
        profile.database().transaction(|c| {
            let exists: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='channel_custody_observations')", [], |r| r.get(0))?;
            if !exists { c.execute_batch(SCHEMA)?; }
            manifest::validate_ddl(c, SCHEMA)
        })?;
        #[cfg(test)]
        let mut replayed_records = 0;
        let source = PublishedHistorySource::open(
            profile.clone(),
            path,
            password,
            CHANNEL_CUSTODY,
            |c, path, password| {
                let file = EncryptedRecordLog::<CustodyRecord>::open_with_visitor(
                    path,
                    password,
                    MAGIC,
                    |row| {
                        #[cfg(test)]
                        {
                            replayed_records += 1;
                        }
                        let (peer, held) = row
                            .peer
                            .strip_prefix('!')
                            .map_or((row.peer.as_str(), true), |peer| (peer, false));
                        Self::put_on(c, row.event, peer, held)?;
                        Ok(())
                    },
                )?;
                file.sync()
            },
        )?;
        Ok(Self {
            profile,
            source,
            revision: 0,
            #[cfg(test)]
            peer_reads: Default::default(),
            #[cfg(test)]
            replayed_records,
        })
    }
    fn put_on(c: &Connection, event: EventId, peer: &str, held: bool) -> Result<bool, LogError> {
        let changed = c.execute("INSERT INTO channel_custody_observations(event,peer,held) VALUES(?1,?2,?3) ON CONFLICT(event,peer) DO UPDATE SET held=excluded.held WHERE held<>excluded.held", params![event.as_bytes().as_slice(), peer, held])?;
        Ok(changed != 0)
    }
    /// Runtime invalidation only; durable rows remain authoritative.
    pub(in crate::node) fn revision(&self) -> u64 {
        self.revision
    }
    pub(in crate::node) fn peers(&self, event: EventId) -> Result<HashSet<String>, LogError> {
        self.profile.database().read(|c| {
            #[cfg(test)]
            self.peer_reads.set(self.peer_reads.get() + 1);
            let mut statement = c.prepare_cached(
                "SELECT peer FROM channel_custody_observations WHERE event=?1 AND held=1",
            )?;
            statement
                .query_map([event.as_bytes().as_slice()], |r| r.get(0))?
                .collect::<Result<_, _>>()
                .map_err(Into::into)
        })
    }
    pub(in crate::node) fn repair_page(
        &self,
        keys: &[(u64, EventId)],
    ) -> Result<RepairPeerPage, LogError> {
        if keys.len() > RepairPeerPage::WIDTH {
            return Err(LogError::InvalidPageBudget);
        }
        if keys.is_empty() {
            return Ok(RepairPeerPage::default());
        }
        let ids: [Option<&[u8]>; RepairPeerPage::WIDTH] =
            std::array::from_fn(|i| keys.get(i).map(|(_, id)| id.as_bytes().as_slice()));
        self.profile.database().read(|c| {
            #[cfg(test)]
            self.peer_reads.set(self.peer_reads.get() + 1);
            let mut statement = c.prepare_cached(
                "SELECT event,peer FROM channel_custody_observations
                 WHERE event IN (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) AND held=1 LIMIT 257",
            )?;
            let mut rows = statement.query(rusqlite::params_from_iter(ids))?;
            let mut held: HashMap<_, HashSet<String>> =
                keys.iter().map(|(_, id)| (*id, HashSet::new())).collect();
            let mut count = 0;
            while let Some(row) = rows.next()? {
                // Never treat a truncated set as evidence of a missing replica.
                if count == 256 {
                    return Ok(RepairPeerPage::default());
                }
                let id = EventId::new(row.get::<_, [u8; 32]>(0)?);
                held.entry(id).or_default().insert(row.get(1)?);
                count += 1;
            }
            Ok(RepairPeerPage {
                revision: self.revision,
                held,
            })
        })
    }

    pub(in crate::node) fn repair_peers(
        &self,
        page: &mut RepairPeerPage,
        event: EventId,
    ) -> Result<HashSet<String>, LogError> {
        if page.revision == self.revision
            && let Some(peers) = page.held.remove(&event)
        {
            return Ok(peers);
        }
        self.peers(event)
    }

    pub(in crate::node) fn observations_after(
        &self,
        after: Option<&(EventId, String)>,
    ) -> Result<Vec<CustodyDecision>, LogError> {
        self.profile.database().read(|c| {
            let query = if after.is_some() {
                "SELECT event,peer,held FROM channel_custody_observations WHERE (event,peer)>(?1,?2) ORDER BY event,peer LIMIT 32"
            } else {
                "SELECT event,peer,held FROM channel_custody_observations WHERE ?1 IS NULL AND ?2 IS NULL ORDER BY event,peer LIMIT 32"
            };
            let mut statement = c.prepare_cached(query)?;
            let mut rows = statement.query(params![after.map(|(event,_)| event.as_bytes().as_slice()), after.map(|(_,peer)| peer.as_str())])?;
            let mut page = Vec::new();
            while let Some(row) = rows.next()? {
                let bytes: Vec<u8> = row.get(0)?;
                let event = bytes.try_into().map(EventId::new).map_err(|_| LogError::CorruptFile("invalid custody event identity".into()))?;
                page.push(((event, row.get(1)?), row.get(2)?));
            }
            Ok(page)
        })
    }
    pub(in crate::node) fn confirm(&mut self, event: EventId, peer: &str) -> Result<(), LogError> {
        if peer.starts_with('!') {
            return Err(LogError::CorruptFile("invalid custody peer".into()));
        }
        self.source.check_write()?;
        let next = self
            .revision
            .checked_add(1)
            .ok_or(LogError::RepositoryCounterExhausted)?;
        let changed = self
            .profile
            .database()
            .transaction(|c| Self::put_on(c, event, peer, true))?;
        if changed {
            self.revision = next;
        }
        Ok(())
    }
    pub(in crate::node) fn revoke(&mut self, event: EventId, peer: &str) -> Result<(), LogError> {
        self.source.check_write()?;
        let next = self
            .revision
            .checked_add(1)
            .ok_or(LogError::RepositoryCounterExhausted)?;
        let changed = self.profile.database().transaction(|c| {
            let held: Option<bool> = c
                .query_row(
                    "SELECT held FROM channel_custody_observations WHERE event=?1 AND peer=?2",
                    params![event.as_bytes().as_slice(), peer],
                    |r| r.get(0),
                )
                .optional()?;
            if held == Some(true) {
                return Self::put_on(c, event, peer, false);
            }
            Ok(false)
        })?;
        if changed {
            self.revision = next;
        }
        Ok(())
    }
}
