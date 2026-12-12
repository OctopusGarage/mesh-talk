//! Finite wire membership is independent of preparation progress.
use super::*;
use crate::postoffice::{
    FederatedMailbox,
    storage::federation::{SessionLease, local::MismatchProgress},
};
pub(super) const SELECT_CONDITIONAL_STAMP: &str = "SELECT m.store_uuid,d.next_commit,d.source_revision,r.inventory_visibility_epoch,r.expired_cutoff,p.phase,p.queued,p.generation,p.ready_generation,p.tail_after FROM mesh_database_metadata m CROSS JOIN relay_runtime r CROSS JOIN relay_digest_preparation p JOIN event_domains d ON d.domain=CAST(?1 AS BLOB) WHERE m.singleton=1 AND r.singleton=1 AND p.singleton=1";

#[derive(Clone, Copy)]
pub(crate) struct InventoryCheckpoint {
    commit: i64,
    source: i64,
    visibility: i64,
    cutoff: Option<u64>,
}

pub(crate) struct InventoryView {
    owner: Arc<ProfileStorage>,
    commit: i64,
    upper: Option<Vec<u8>>,
    cutoff: Option<u64>,
    visibility: i64,
    token: Arc<()>,
}
#[derive(Clone)]
pub(crate) struct InventoryCursor {
    after: Vec<u8>,
    token: Arc<()>,
}
pub(crate) struct InventoryPage {
    pub entries: Vec<FederatedMailbox>,
    pub examined: usize,
    pub after: Option<InventoryCursor>,
}
impl IndexedRelayState {
    /// Read-only invalidation token for a previously completed equal inventory.
    /// The endpoint supplies its own lifetime nonce and authenticated peer proof;
    /// this token alone never authorizes custody or skips inventory validation.
    #[cfg(test)]
    pub(crate) fn conditional_inventory_stamp_at(
        &self,
        now: u64,
    ) -> Result<Option<[u8; 32]>, LogError> {
        Ok(self
            .conditional_inventory_snapshot_at(now)?
            .map(|(stamp, _)| stamp))
    }
    pub(crate) fn conditional_inventory_snapshot_at(
        &self,
        now: u64,
    ) -> Result<Option<([u8; 32], InventoryCheckpoint)>, LogError> {
        self.profile.database().read(|c| {
            require_ready(c)?;
            type StampRow = (Vec<u8>, i64, i64, i64, Option<Vec<u8>>, i64, i64, i64, i64, i64);
            let (uuid, commit, source, visibility, cutoff, phase, queued, generation, ready, tail): StampRow = c.prepare_cached(SELECT_CONDITIONAL_STAMP)?.query_row([RELAY_EVENTS.0.as_slice()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?)))?;
            if uuid.len() != 16 || [commit, source, visibility, generation, ready, tail].iter().any(|value| *value < 0) {
                return Err(invalid("invalid conditional inventory stamp authority"));
            }
            let cutoff = cutoff.map(decode_time).transpose()?;
            if phase != 2 || queued != 0 || ready != generation || tail != commit {
                return Ok(None);
            }
            // Do not advance expiry here. A due policy transition selects the
            // ordinary path, whose existing transaction owns its durable cutoff.
            if self.next_short_deadline_on(c)?.is_some_and(|deadline| deadline <= now)
                || self.next_arrival_on(c, cutoff)?.and_then(|first| first.checked_add(crate::postoffice::MAX_RELAY_AGE.as_secs())).is_some_and(|deadline| deadline <= now)
            {
                return Ok(None);
            }
            let mut hash = Sha256::new();
            hash.update(b"MeshTalkConditionalRelayInventoryV1\0");
            hash.update(uuid);
            for value in [commit, source, visibility, phase, queued, generation, ready, tail] {
                hash.update(value.to_be_bytes());
            }
            match cutoff {
                Some(value) => { hash.update([1]); hash.update(value.to_be_bytes()); }
                None => hash.update([0]),
            }
            Ok(Some((hash.finalize().into(), InventoryCheckpoint { commit, source, visibility, cutoff })))
        })
    }

    /// Appends advance both counters once; any retirement or removal advances
    /// source independently. Require every ordinal before treating this as an
    /// exhaustive changed set. The role visibility fence covers origin/expiry.
    pub(crate) fn inventory_append_tail(
        &self,
        base: InventoryCheckpoint,
        current: InventoryCheckpoint,
        limit: usize,
    ) -> Result<Option<Vec<ConversationId>>, LogError> {
        let count = current.commit - base.commit;
        if !(0..=limit as i64).contains(&count)
            || current.source - base.source != count
            || current.visibility != base.visibility
            || current.cutoff != base.cutoff
        {
            return Ok(None);
        }
        self.profile.database().read(|c| {
            let mut stmt = c.prepare_cached("SELECT conversation FROM retained_events INDEXED BY retained_events_domain_commits WHERE domain=CAST(?1 AS BLOB) AND commit_ordinal>=CAST(?2 AS INTEGER) AND commit_ordinal<CAST(?3 AS INTEGER) ORDER BY commit_ordinal")?;
            let rows = stmt.query_map(params![RELAY_EVENTS.0.as_slice(), base.commit, current.commit], |r| r.get::<_, Vec<u8>>(0))?;
            let mut seen = 0;
            let mut ids = Vec::new();
            for row in rows {
                seen += 1;
                let id = id(row?)?;
                if crate::postoffice::opaque::RelayMailbox::is_federated_id(&id) && !ids.contains(&id) {
                    ids.push(id);
                }
            }
            Ok((seen == count).then_some(ids))
        })
    }

    pub(crate) fn selected_inventory_subset_at(
        &self,
        view: &InventoryView,
        session: &SessionLease,
        ids: &[ConversationId],
        now: u64,
    ) -> Result<Vec<FederatedMailbox>, LogError> {
        if ids.len() > PAGE {
            return Err(LogError::InvalidPageBudget);
        }
        self.session_derived_transaction(now, Some(session), false, |c, cutoff| {
            self.validate_inventory_on(c, cutoff, view)?;
            let commit: i64 = c
                .prepare_cached(
                    "SELECT next_commit FROM event_domains WHERE domain=CAST(?1 AS BLOB)",
                )?
                .query_row([RELAY_EVENTS.0.as_slice()], |r| r.get(0))?;
            if commit != view.commit {
                return Err(LogError::StaleCursor);
            }
            let mut entries = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(binding) = self.digest_binding_on(c, id, cutoff)? {
                    let cached = self
                        .cached_digest_on(c, id, binding)?
                        .ok_or(LogError::StaleCursor)?;
                    entries.push(FederatedMailbox {
                        id: *id,
                        digest: cached.federation,
                        first_seen_secs: crate::postoffice::federation_retention_origin(
                            id,
                            binding.first,
                        ),
                    });
                }
            }
            session.stage_local_batch_on(c, &entries, now)?;
            session.finish_local_frame_on(c, entries.len(), true)?;
            Ok(entries)
        })
    }

    pub(crate) fn inventory_view_at(&self, now: u64) -> Result<InventoryView, LogError> {
        self.derived_transaction(now,|c,cutoff|{
            self.start_preparation_on(c)?;
            let commit=c.prepare_cached("SELECT next_commit FROM event_domains WHERE domain=?1")?.query_row([RELAY_EVENTS.0.as_slice()],|r|r.get(0))?;
            let upper=c.prepare_cached("SELECT conversation FROM relay_mailboxes WHERE domain=?1 ORDER BY conversation DESC LIMIT 1")?.query_row([RELAY_ARRIVALS.as_slice()],|r|r.get(0)).optional()?;
            let visibility=c.prepare_cached("SELECT inventory_visibility_epoch FROM relay_runtime WHERE singleton=1")?.query_row([],|r|r.get(0))?;
            Ok(InventoryView{owner:self.profile.clone(),commit,upper,cutoff,visibility,token:Arc::new(())})
        })
    }
    fn validate_inventory_on(
        &self,
        c: &Connection,
        cutoff: Option<u64>,
        view: &InventoryView,
    ) -> Result<(), LogError> {
        if !Arc::ptr_eq(&self.profile, &view.owner) {
            return Err(LogError::StaleCursor);
        }
        let visibility: i64 = c
            .prepare_cached(
                "SELECT inventory_visibility_epoch FROM relay_runtime WHERE singleton=1",
            )?
            .query_row([], |r| r.get(0))?;
        if visibility != view.visibility || cutoff != view.cutoff {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn validate_inventory_at(
        &self,
        view: &InventoryView,
        now: u64,
    ) -> Result<(), LogError> {
        self.derived_transaction(now, |c, cutoff| self.validate_inventory_on(c, cutoff, view))
    }
    /// Bound raw metadata BEFORE eligibility/federated-ID/commit tests. A page
    /// with zero emitted but a continuation is progress, never EOF/convergence.
    #[cfg(test)]
    pub(crate) fn inventory_page_at(
        &self,
        view: &InventoryView,
        after: Option<&InventoryCursor>,
        examined: usize,
        now: u64,
    ) -> Result<InventoryPage, LogError> {
        self.inventory_page_inner_at(view, None, after, examined, now)
    }
    /// Select, cache-bind and persist the exact sent snapshot in one role Tx.
    pub(crate) fn selected_inventory_page_at(
        &self,
        view: &InventoryView,
        session: &SessionLease,
        after: Option<&InventoryCursor>,
        examined: usize,
        now: u64,
    ) -> Result<InventoryPage, LogError> {
        if !session.belongs_to(&self.profile) {
            return Err(LogError::StaleCursor);
        }
        self.inventory_page_inner_at(view, Some(session), after, examined, now)
    }
    fn inventory_page_inner_at(
        &self,
        view: &InventoryView,
        session: Option<&SessionLease>,
        after: Option<&InventoryCursor>,
        examined: usize,
        now: u64,
    ) -> Result<InventoryPage, LogError> {
        if examined == 0 || examined > PAGE {
            return Err(LogError::InvalidPageBudget);
        }
        if after.is_some_and(|a| !Arc::ptr_eq(&a.token, &view.token)) {
            return Err(LogError::StaleCursor);
        }
        self.session_derived_transaction(now,session,false,|c,cutoff|{
            self.validate_inventory_on(c,cutoff,view)?;
            let rows={let mut q=c.prepare_cached("SELECT conversation FROM relay_mailboxes WHERE domain=?1 AND conversation>?2 AND conversation<=?3 ORDER BY conversation LIMIT ?4")?;
                q.query_map(params![RELAY_ARRIVALS.as_slice(),after.map_or(&[][..],|a|a.after.as_slice()),view.upper,examined as i64],|r|r.get::<_,Vec<u8>>(0))?.collect::<Result<Vec<_>,_>>()?};
            let mut entries=Vec::new();
            for row in &rows {
                let conv=id(row.clone())?;
                if !super::super::super::super::opaque::RelayMailbox::is_federated_id(&conv){continue}
                let Some(binding)=self.digest_binding_on(c,&conv,cutoff)? else{continue};
                let commits:(Option<i64>,Option<i64>)=c.prepare_cached("SELECT (SELECT commit_ordinal FROM retained_events INDEXED BY retained_events_commit WHERE domain=?1 AND conversation=?2 ORDER BY commit_ordinal LIMIT 1),(SELECT commit_ordinal FROM retained_events INDEXED BY retained_events_commit WHERE domain=?1 AND conversation=?2 ORDER BY commit_ordinal DESC LIMIT 1)")?.query_row(params![RELAY_EVENTS.0.as_slice(),conv.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;
                let (Some(first),Some(last))=commits else{return Err(invalid("eligible inventory mailbox lacks events"))};
                if first>=view.commit {continue}
                if last>=view.commit{return Err(LogError::StaleCursor)}
                let Some(cache)=self.cached_digest_on(c,&conv,binding)? else{
                    // Active exchanges may retain a bounded derived demand.
                    // A revoked exchange must roll back even this early miss.
                    self.demand_on(c,&conv,cutoff)?;
                    return Err(LogError::RelayCapacityUnavailable)
                };
                entries.push(FederatedMailbox{id:conv,digest:cache.federation,first_seen_secs:crate::postoffice::federation_retention_origin(&conv,binding.first)});
            }
            self.validate_inventory_on(c,cutoff,view)?;
            let after=(rows.len()==examined && rows.last()!=view.upper.as_ref()).then(||InventoryCursor{after:rows.last().expect("nonzero budget").clone(),token:view.token.clone()});
            if let Some(session)=session {
                session.stage_local_batch_on(c,&entries,now)?;
            }
            Ok(InventoryPage{entries,examined:rows.len(),after})
        })
    }
}

impl IndexedRelayState {
    pub(crate) fn finish_inventory_frame_at(
        &self,
        view: &InventoryView,
        session: &SessionLease,
        entries: usize,
        last: bool,
        now: u64,
    ) -> Result<(), LogError> {
        if !session.belongs_to(&self.profile) {
            return Err(LogError::StaleCursor);
        }
        self.session_derived_transaction(now, Some(session), false, |c, cutoff| {
            self.validate_inventory_on(c, cutoff, view)?;
            session.finish_local_frame_on(c, entries, last)
        })
    }
    pub(crate) fn begin_inventory_mismatch_at(
        &self,
        view: &InventoryView,
        session: &SessionLease,
        pivot: Option<&ConversationId>,
        now: u64,
    ) -> Result<(), LogError> {
        if !session.belongs_to(&self.profile) {
            return Err(LogError::StaleCursor);
        }
        self.session_derived_transaction(now, Some(session), true, |c, cutoff| {
            self.validate_inventory_on(c, cutoff, view)?;
            session.begin_mismatch_on(c, pivot)
        })
    }
    pub(crate) fn inventory_mismatch_step_at(
        &self,
        view: &InventoryView,
        session: &SessionLease,
        examined: usize,
        emitted: usize,
        now: u64,
    ) -> Result<MismatchProgress, LogError> {
        if !session.belongs_to(&self.profile) {
            return Err(LogError::StaleCursor);
        }
        self.session_derived_transaction(now, Some(session), true, |c, cutoff| {
            self.validate_inventory_on(c, cutoff, view)?;
            session.mismatch_step_on(c, examined, emitted)
        })
    }
}
