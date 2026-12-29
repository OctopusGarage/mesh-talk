//! Compressed canonical summaries in the encrypted participant-work database.
//! Derived rows retire with their authorized selection; no plaintext sidecar.
use super::index::{self, Prefix, RangeRead, Summary, SummaryFrame};
use crate::eventlog::{LogError, repository::RepositoryOwner};
use rusqlite::{Connection, OptionalExtension, params};

// Keep only pure singleton computations, never a claim about lane contents.
// A collision replaces one entry. The live SQL edges and leaf remain authoritative.
const SINGLETON_DEPTH: u16 = 16;
const MAX_SINGLETON_SLOTS: usize = 1024;
#[cfg(test)]
thread_local! {
    static SINGLETON_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
const SUMMARY_LOOKUP: &str =
    "SELECT count,digest FROM participant_work.participant_sync_range_nodes
             WHERE view=?1 AND lane=?2 AND bits=?3 AND key=?4";
// One live view row distinguishes a missing prefix or ID from retirement.
// Never reuse membership or a digest across changes to a lane.
const LIVE_SUMMARY: &str =
    "SELECT n.count,n.digest,n.view FROM participant_work.participant_sync_views v
     LEFT JOIN participant_work.participant_sync_range_nodes n
       ON n.view=v.id AND n.lane=CAST(?2 AS BLOB) AND n.bits=CAST(?3 AS INTEGER)
          AND n.key=CAST(?4 AS BLOB)
     WHERE v.id=CAST(?1 AS BLOB) AND v.retired=0";
const LIVE_CONTAINS: &str =
    "SELECT EXISTS(SELECT 1 FROM participant_work.participant_sync_range_ids r
                   WHERE r.view=v.id AND r.lane=CAST(?2 AS BLOB) AND r.id=CAST(?3 AS BLOB))
     FROM participant_work.participant_sync_views v
     WHERE v.id=CAST(?1 AS BLOB) AND v.retired=0";
const BEFORE: &str = "SELECT id FROM participant_work.participant_sync_range_ids
                 WHERE view=?1 AND lane=?2 AND id<?3 ORDER BY id DESC LIMIT 1";
const AFTER: &str = "SELECT id FROM participant_work.participant_sync_range_ids
                 WHERE view=?1 AND lane=?2 AND id>?3 ORDER BY id LIMIT 1";
const FIRST: &str = "SELECT id FROM participant_work.participant_sync_range_ids
            WHERE view=?1 AND lane=?2 AND id>=?3 AND id<=?4 ORDER BY id ASC LIMIT 1";
const LAST: &str = "SELECT id FROM participant_work.participant_sync_range_ids
            WHERE view=?1 AND lane=?2 AND id>=?3 AND id<=?4 ORDER BY id DESC LIMIT 1";

#[derive(Clone, Copy)]
enum KnownEdge {
    First([u8; 32]),
    Last([u8; 32]),
    Both([u8; 32]),
}

fn inclusive_upper(p: Prefix) -> [u8; 32] {
    let mut upper = p.key();
    let whole = usize::from(p.bits()) / 8;
    if let Some((partial, suffix)) = upper[whole..].split_first_mut() {
        *partial |= u8::MAX >> (p.bits() % 8);
        suffix.fill(u8::MAX);
    }
    upper
}

#[cfg(test)]
#[test]
fn sql_range_upper_bound_matches_every_prefix_length() {
    for bits in 0..=256 {
        let prefix = Prefix::new(bits, [0xa5; 32]).unwrap();
        let mut expected = prefix.key();
        for bit in usize::from(bits)..256 {
            expected[bit / 8] |= 128 >> (bit % 8);
        }
        assert_eq!(inclusive_upper(prefix), expected, "prefix length {bits}");
    }
}

struct Singleton {
    id: [u8; 32],
    digest: [u8; 32],
}

pub(crate) struct SqlIndex {
    database: RepositoryOwner,
    view: [u8; 16],
    lane: [u8; 16],
    revision: u64,
    singletons: Vec<Option<Singleton>>,
}
impl SqlIndex {
    pub(super) fn is_source_for(&self, view: [u8; 16]) -> bool {
        self.view == view && self.lane[15] == 0
    }
    pub(crate) fn same_selection_lane(&self, other: &Self) -> bool {
        self.view == other.view && self.lane[15] == other.lane[15]
    }
    pub(crate) fn new(database: RepositoryOwner, view: [u8; 16], lane: u8) -> Self {
        {
            use rand_core::RngCore;
            let mut generation = [0; 16];
            rand_core::OsRng.fill_bytes(&mut generation);
            generation[15] = lane;
            Self {
                database,
                view,
                lane: generation,
                revision: 0,
                singletons: Vec::new(),
            }
        }
    }
    pub(super) fn scratch_bytes(&self) -> usize {
        self.singletons.capacity() * std::mem::size_of::<Option<Singleton>>()
    }

    fn singleton_slot(&self, id: &[u8; 32]) -> usize {
        usize::from(u16::from_le_bytes([id[0], id[1]])) & self.singletons.len().saturating_sub(1)
    }

    // Grow only after a page commits. Each doubling adds one more address
    // bit, so an old entry either stays put or moves into the new half.
    fn reserve_singletons(&mut self, count: u64) {
        let slots = (count.clamp(256, MAX_SINGLETON_SLOTS as u64) as usize).next_power_of_two();
        let old = self.singletons.len();
        if slots <= old {
            return;
        }
        self.singletons.resize_with(slots, || None);
        for i in 0..old {
            if let Some(saved) = self.singletons[i].take() {
                let slot = self.singleton_slot(&saved.id);
                self.singletons[slot] = Some(saved);
            }
        }
    }

    fn release_scratch(&mut self) {
        self.singletons = Vec::new();
    }

    fn validate(&self, c: &Connection) -> Result<(), LogError> {
        let active:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM participant_work.participant_sync_views WHERE id=?1 AND retired=0)",[self.view.as_slice()],|r|r.get(0))?;
        if active {
            Ok(())
        } else {
            Err(LogError::StaleCursor)
        }
    }
    fn live_summary_on(&self, c: &Connection, p: Prefix) -> Result<Summary, LogError> {
        {
            let mut stmt = c.prepare_cached(LIVE_SUMMARY)?;
            let mut rows = stmt.query(params![
                self.view.as_slice(),
                self.lane.as_slice(),
                p.bits(),
                p.key().as_slice()
            ])?;
            let row = rows.next()?.ok_or(LogError::StaleCursor)?;
            // The non-null key distinguishes a missing node from a bad count.
            // A missing node can still describe a compressed path.
            if !matches!(row.get_ref(2)?, rusqlite::types::ValueRef::Null) {
                return Self::decode_summary(row);
            }
        }
        self.compressed_summary(c, p, None)
    }

    fn compressed_summary(
        &self,
        c: &Connection,
        p: Prefix,
        known: Option<KnownEdge>,
    ) -> Result<Summary, LogError> {
        let upper = inclusive_upper(p);
        // Reuse the two plans only. Range contents can change inside the
        // current transaction, so bind every boundary on every lookup.
        let edge = |sql: &str| -> Result<Option<[u8; 32]>, LogError> {
            let id: Option<Vec<u8>> = c
                .prepare_cached(sql)?
                .query_row(
                    params![
                        self.view.as_slice(),
                        self.lane.as_slice(),
                        p.key().as_slice(),
                        upper.as_slice()
                    ],
                    |r| r.get(0),
                )
                .optional()?;
            id.map(|v| v.try_into().map_err(|_| LogError::StaleCursor))
                .transpose()
        };
        let first = match known {
            Some(KnownEdge::First(id) | KnownEdge::Both(id)) => id,
            Some(KnownEdge::Last(_)) => edge(FIRST)?.ok_or(LogError::StaleCursor)?,
            None => match edge(FIRST)? {
                Some(id) => id,
                None => return Ok(index::empty()),
            },
        };
        let last = match known {
            Some(KnownEdge::Last(id) | KnownEdge::Both(id)) => id,
            _ => edge(LAST)?.ok_or(LogError::StaleCursor)?,
        };
        let base = Prefix::common(first, last);
        let stored = self
            .stored_summary(c, base)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        // A deeper request or a branch needs the full stored path. Even for
        // one ID, never let an optimization hide a changed or malformed row.
        if first == last
            && p.bits() <= SINGLETON_DEPTH
            && let Some(Some(saved)) = self.singletons.get(self.singleton_slot(&first))
            && saved.id == first
            && stored == Summary::leaf(first)
        {
            #[cfg(test)]
            SINGLETON_HITS.set(SINGLETON_HITS.get() + 1);
            let anchor = Prefix::new(SINGLETON_DEPTH, first).unwrap();
            return Summary {
                count: 1,
                digest: saved.digest,
            }
            .lift(anchor, p)
            .ok_or(LogError::StaleCursor);
        }
        stored.lift(base, p).ok_or(LogError::StaleCursor)
    }

    #[cfg(test)]
    pub(crate) fn take_singleton_hits(&self) -> usize {
        SINGLETON_HITS.replace(0)
    }

    #[cfg(test)]
    pub(crate) fn take_live_runs(&self) -> Result<i32, LogError> {
        self.take_runs([LIVE_SUMMARY, LIVE_CONTAINS])
    }

    #[cfg(test)]
    pub(crate) fn take_edge_runs(&self) -> Result<i32, LogError> {
        self.take_runs([FIRST, LAST])
    }

    #[cfg(test)]
    pub(crate) fn take_neighbor_runs(&self) -> Result<i32, LogError> {
        self.take_runs([BEFORE, AFTER])
    }

    #[cfg(test)]
    fn take_runs(&self, queries: [&str; 2]) -> Result<i32, LogError> {
        self.database.read(|c| {
            let mut runs = 0;
            for sql in queries {
                runs += c
                    .prepare_cached(sql)?
                    .reset_status(rusqlite::StatementStatus::Run);
            }
            Ok(runs)
        })
    }

    #[cfg(test)]
    pub(crate) fn take_lookup_runs(&self) -> Result<i32, LogError> {
        self.database.read(|c| {
            Ok(c.prepare_cached(SUMMARY_LOOKUP)?
                .reset_status(rusqlite::StatementStatus::Run))
        })
    }

    fn stored_summary(&self, c: &Connection, prefix: Prefix) -> Result<Option<Summary>, LogError> {
        let mut lookup = c.prepare_cached(SUMMARY_LOOKUP)?;
        let mut rows = lookup.query(params![
            self.view.as_slice(),
            self.lane.as_slice(),
            prefix.bits(),
            prefix.key().as_slice()
        ])?;
        rows.next()?.map(Self::decode_summary).transpose()
    }

    fn decode_summary(row: &rusqlite::Row<'_>) -> Result<Summary, LogError> {
        let count: i64 = row.get(0)?;
        let digest: Vec<u8> = row.get(1)?;
        Ok(Summary {
            count: usize::try_from(count).map_err(|_| LogError::StaleCursor)?,
            digest: digest.try_into().map_err(|_| LogError::StaleCursor)?,
        })
    }

    /// Reuse a failed builder's namespace only after bounded retirement. A
    /// partial clear is never exposed as an authorized summary.
    pub(crate) fn clear_step(&mut self) -> Result<bool, LogError> {
        self.release_scratch();
        let complete=self.database.selection_work_transaction(|tx|{
            self.validate(tx)?;
            let mut remaining=128i64;
            for (table,key) in [("participant_sync_range_ids","id"),("participant_sync_range_nodes","bits,key")] {
                let removed=tx.execute(&format!("DELETE FROM participant_work.{table} WHERE view=?1 AND lane=?2 AND ({key}) IN (SELECT {key} FROM participant_work.{table} WHERE view=?1 AND lane=?2 LIMIT ?3)"),params![self.view.as_slice(),self.lane.as_slice(),remaining])?;
                remaining-=removed as i64;
                if remaining==0 {return Ok(false);}
            }
            Ok(true)
        })?;
        if complete {
            self.revision = 0;
        }
        Ok(complete)
    }
    pub(crate) fn insert_page(&mut self, ids: &[[u8; 32]], more: bool) -> Result<(), LogError> {
        if ids.len() > 32 {
            return Err(LogError::InvalidPageBudget);
        }
        let next = self
            .revision
            .checked_add(ids.len() as u64)
            .ok_or(LogError::RepositoryCounterExhausted)?;
        let mut computed = more.then(|| Vec::with_capacity(ids.len()));
        self.database.selection_work_transaction(|tx| {
            self.validate(tx)?;
            if ids.is_empty() {
                return Ok(());
            }
            self.insert_sorted_page(tx, ids, computed.as_mut())
        })?;
        crate::storage::work_summary::range_page(self.lane[15], self.revision, ids.len(), more);
        // Publish only after commit. A failed page cannot displace earlier hits.
        if !more {
            self.release_scratch();
        } else if !ids.is_empty() {
            self.reserve_singletons(next);
        }
        for saved in computed.into_iter().flatten() {
            let slot = self.singleton_slot(&saved.id);
            self.singletons[slot] = Some(saved);
        }
        self.revision = next;
        Ok(())
    }
    fn insert_sorted_page(
        &self,
        tx: &Connection,
        ids: &[[u8; 32]],
        mut computed: Option<&mut Vec<Singleton>>,
    ) -> Result<(), LogError> {
        let mut insert = tx.prepare_cached(
                "INSERT INTO participant_work.participant_sync_range_ids(view,lane,id) VALUES(?1,?2,?3)",
            )?;
        // All IDs are visible only inside this transaction. Sort the bounded
        // page so siblings can share one parent update, even for shuffled input.
        let mut page = ids.to_vec();
        page.sort_unstable();
        for id in &page {
            insert.execute(params![
                self.view.as_slice(),
                self.lane.as_slice(),
                id.as_slice()
            ])?;
        }
        // A fresh lane (or a fully cleared one) has no older siblings.
        // The sorted page supplies both bounds and every nonempty sibling
        // comes from pending. Failed transactions never advance revision.
        let (first, last, mut neighbors) = if self.revision == 0 {
            (page[0], page[page.len() - 1], None)
        } else {
            let bound = |query: &str| -> Result<[u8; 32], LogError> {
                let bytes: Vec<u8> = tx
                    .prepare_cached(query)?
                    .query_row(params![self.view.as_slice(), self.lane.as_slice()], |r| {
                        r.get(0)
                    })?;
                bytes.try_into().map_err(|_| LogError::StaleCursor)
            };
            let first = bound(
                "SELECT id FROM participant_work.participant_sync_range_ids WHERE view=?1 AND lane=?2 ORDER BY id LIMIT 1",
            )?;
            let last = bound(
                "SELECT id FROM participant_work.participant_sync_range_ids WHERE view=?1 AND lane=?2 ORDER BY id DESC LIMIT 1",
            )?;
            let before = tx.prepare_cached(BEFORE)?;
            let after = tx.prepare_cached(AFTER)?;
            (first, last, Some((before, after)))
        };
        let mut put = tx.prepare_cached(
            "INSERT OR REPLACE INTO participant_work.participant_sync_range_nodes
             (view,lane,bits,key,count,digest) VALUES(?1,?2,?3,?4,?5,?6)",
        )?;
        let shared = Prefix::common(first, last).bits();
        // Pending left children are nested in increasing depth. Each belongs
        // to a distinct earlier ID in this page. Never reuse across commits.
        let empty = index::empty();
        let mut pending = Vec::with_capacity(page.len());
        let mut previous_edge = None;
        for (i, id) in page.iter().enumerate() {
            let neighbor =
                |stmt: &mut rusqlite::Statement<'_>| -> Result<Option<[u8; 32]>, LogError> {
                    let bytes: Option<Vec<u8>> = stmt
                        .query_row(
                            params![self.view.as_slice(), self.lane.as_slice(), id.as_slice()],
                            |r| r.get(0),
                        )
                        .optional()?;
                    bytes
                        .map(|v| v.try_into().map_err(|_| LogError::StaleCursor))
                        .transpose()
                };
            // A left sibling can contain only smaller IDs, a right sibling
            // only larger ones. The nearest ID on that side bounds how deep
            // a nonempty sibling can be, even across a long shared prefix.
            let (left, right) = if let Some((before, after)) = neighbors.as_mut() {
                let depth = |n| (Prefix::common(*id, n).bits(), n);
                // All IDs are already inserted. Only a strict successor
                // equal to this ID proves that no older ID lies between.
                let left = match previous_edge {
                    Some((next, prev)) if next == *id => Some(prev),
                    _ if *id == first => None,
                    _ => neighbor(before)?,
                };
                let right = if *id == last { None } else { neighbor(after)? };
                previous_edge = right.map(|next| (next, *id));
                (left.map(depth), right.map(depth))
            } else {
                (None, None)
            };
            let split = page
                .get(i + 1)
                .map(|next| Prefix::common(*id, *next).bits());
            let mut carry = Summary::leaf(*id);
            self.put(&mut put, Prefix::new(256, *id).unwrap(), carry)?;
            for bits in (shared..256).rev() {
                if split == Some(bits) {
                    pending.push((bits, carry));
                    break;
                }
                let right_child = id[usize::from(bits) / 8] & (128 >> (bits % 8)) != 0;
                let nearest = if right_child {
                    left.as_ref()
                } else {
                    right.as_ref()
                };
                let sibling = if pending.last().is_some_and(|(depth, _)| *depth == bits) {
                    debug_assert!(right_child);
                    pending.pop().unwrap().1
                } else if nearest.is_none_or(|(depth, _)| bits > *depth) {
                    empty
                } else {
                    let children = Prefix::new(bits, *id).unwrap().children().unwrap();
                    // Only at the exact divergence is the predecessor the
                    // left subtree's maximum (or successor the right minimum).
                    // At shallower splits the neighbor is on our own side.
                    let known = nearest.and_then(|&(depth, n)| {
                        let far = if right_child { first } else { last };
                        if bits != depth {
                            None
                        } else if n == far {
                            Some(KnownEdge::Both(n))
                        } else if right_child {
                            Some(KnownEdge::Last(n))
                        } else {
                            Some(KnownEdge::First(n))
                        }
                    });
                    // The transaction already validated the view before insertion.
                    let sibling = children[usize::from(!right_child)];
                    match self.stored_summary(tx, sibling)? {
                        Some(summary) => summary,
                        None => self.compressed_summary(tx, sibling, known)?,
                    }
                };
                carry = if right_child {
                    index::combine(bits, sibling, carry)
                } else {
                    index::combine(bits, carry, sibling)
                };
                if bits == SINGLETON_DEPTH
                    && carry.count == 1
                    && let Some(computed) = &mut computed
                {
                    computed.push(Singleton {
                        id: *id,
                        digest: carry.digest,
                    });
                }
                // Insertions can create branches, never remove one.
                if sibling.count != 0 {
                    self.put(&mut put, Prefix::new(bits, *id).unwrap(), carry)?;
                }
            }
        }
        debug_assert!(pending.is_empty());

        // This is the only writer for both range tables. Each distinct ID adds
        // one ID row and one leaf. A compressed binary tree with n leaves has
        // n - 1 branches, so only the first ID in an empty lane adds no branch.
        // Replacing an ancestor does not grow the tree. Charge before commit
        // so a missing or overflowing counter rolls back the entire page.
        let added = 3 * page.len() as i64 - i64::from(self.revision == 0);
        let charged = tx
            .prepare_cached(
                "UPDATE participant_work.participant_sync_cache_charge
                 SET bytes=bytes+?1 WHERE view=?2",
            )?
            .execute(params![added * 256, self.view.as_slice()])?;
        if charged != 1 {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }
    fn put(
        &self,
        stmt: &mut rusqlite::Statement<'_>,
        p: Prefix,
        s: Summary,
    ) -> Result<(), LogError> {
        stmt.execute(params![
            self.view.as_slice(),
            self.lane.as_slice(),
            p.bits(),
            p.key().as_slice(),
            s.count as i64,
            s.digest.as_slice()
        ])?;
        Ok(())
    }
    pub(crate) fn frame(
        &self,
        scope: [u8; 32],
        view: [u8; 32],
        prefix: Prefix,
    ) -> Result<SummaryFrame, LogError> {
        self.database.read(|c| {
            let summary = self.live_summary_on(c, prefix)?;
            let ids = if summary.count <= 32 {
                let mut stmt = c.prepare_cached(
                    "SELECT id FROM participant_work.participant_sync_range_ids
                     WHERE view=?1 AND lane=?2 AND id>=?3 AND id<=?4 ORDER BY id LIMIT 32",
                )?;
                let rows = stmt.query_map(
                    params![
                        self.view.as_slice(),
                        self.lane.as_slice(),
                        prefix.key().as_slice(),
                        inclusive_upper(prefix).as_slice()
                    ],
                    |r| r.get::<_, Vec<u8>>(0),
                )?;
                rows.map(|r| r?.try_into().map_err(|_| LogError::StaleCursor))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                vec![]
            };
            let frame = SummaryFrame {
                scope,
                view,
                prefix,
                summary,
                singleton: (ids.len() == 1).then(|| ids[0]),
                leaves: if ids.len() > 1 { ids } else { vec![] },
            };
            if !frame.valid_leaves() {
                return Err(LogError::StaleCursor);
            }
            Ok(frame)
        })
    }
}
impl RangeRead for SqlIndex {
    type Error = LogError;
    fn revision(&self) -> u64 {
        self.revision
    }
    fn summary(&self, p: Prefix) -> Result<Summary, LogError> {
        self.database.read(|c| self.live_summary_on(c, p))
    }
    fn contains(&self, id: &[u8; 32]) -> Result<bool, LogError> {
        self.database.read(|c| {
            c.prepare_cached(LIVE_CONTAINS)?
                .query_row(
                    params![self.view.as_slice(), self.lane.as_slice(), id.as_slice()],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(LogError::StaleCursor)
        })
    }
}
