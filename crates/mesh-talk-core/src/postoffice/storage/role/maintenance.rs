//! One persisted pending scope at a time; logical hiding never frees charge.
use super::*;
use crate::eventlog::repository::retirement::{
    RetirementBegin, RetirementBudget, RetirementProgress,
};
use std::time::{Duration, Instant};

const SELECT_PENDING: &str =
    "SELECT conversation FROM relay_mailboxes WHERE domain=?1 AND pending=1 LIMIT 1";
const SELECT_EXPIRED: &str = "SELECT conversation FROM relay_mailboxes WHERE domain=?1 AND pending=0 AND first_seen<=?2 ORDER BY first_seen,conversation LIMIT 1";
// No pending scope remains at this point. A federated origin may lower the
// expiry clock, but can never change this office's admission order.
const SELECT_FIFO: &str = "SELECT conversation FROM retained_events INDEXED BY retained_events_domain_commits WHERE domain=?1 ORDER BY commit_ordinal LIMIT 1";

#[derive(Clone, Copy)]
pub(crate) struct RelayMaintenanceBudget {
    /// Pending, expiry/FIFO candidate, and selected metadata probes; fixed
    /// readiness/cutoff/physical charge authority checks are constant overhead.
    pub examined: usize,
    pub selected_scopes: usize,
    pub reclaim: RetirementBudget,
}
impl Default for RelayMaintenanceBudget {
    fn default() -> Self {
        Self {
            examined: 4,
            selected_scopes: 1,
            reclaim: RetirementBudget::default(),
        }
    }
}
impl RelayMaintenanceBudget {
    #[cfg(test)]
    pub(crate) fn tiny() -> Self {
        Self {
            examined: 4,
            selected_scopes: 1,
            reclaim: RetirementBudget {
                auxiliary: 1,
                edges: 1,
                vertices: 1,
                bytes: 256,
            },
        }
    }
}
#[derive(Default)]
pub(crate) struct RelayMaintenanceProgress {
    pub examined: usize,
    pub selected_scopes: usize,
    pub reclaim: Option<RetirementProgress>,
    pub transaction_latency: Option<Duration>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RelayWork {
    pub next_expiry: Option<u64>,
    pub pending_retirement: bool,
    pub expired: bool,
    pub drain_requested: bool,
}
impl RelayWork {
    pub(crate) fn has_work(self) -> bool {
        self.pending_retirement || self.expired || self.drain_requested
    }
}
impl IndexedRelayState {
    fn selected_id(value: Option<Vec<u8>>) -> Result<Option<ConversationId>, LogError> {
        value
            .map(|v| {
                Ok(ConversationId::new(
                    v.try_into()
                        .map_err(|_| invalid("invalid selected relay scope"))?,
                ))
            })
            .transpose()
    }
    pub(super) fn pending_on(&self, c: &Connection) -> Result<Option<ConversationId>, LogError> {
        Self::selected_id(
            c.prepare_cached(SELECT_PENDING)?
                .query_row([RELAY_ARRIVALS.as_slice()], |r| r.get(0))
                .optional()?,
        )
    }
    fn expired_on(
        &self,
        c: &Connection,
        cutoff: Option<u64>,
        now: u64,
    ) -> Result<Option<ConversationId>, LogError> {
        let sweep = crate::postoffice::custody_sweep_cutoff(now);
        if let Some(short) = self.short_scope_on(c, None, sweep)? {
            return Ok(Some(short));
        }
        let Some(cutoff) = cutoff else {
            return Ok(None);
        };
        Self::selected_id(
            c.prepare_cached(SELECT_EXPIRED)?
                .query_row(
                    params![RELAY_ARRIVALS.as_slice(), cutoff.to_be_bytes().as_slice()],
                    |r| r.get(0),
                )
                .optional()?,
        )
    }
    fn oldest_on(&self, c: &Connection) -> Result<Option<ConversationId>, LogError> {
        Self::selected_id(
            c.prepare_cached(SELECT_FIFO)?
                .query_row([RELAY_EVENTS.0.as_slice()], |r| r.get(0))
                .optional()?,
        )
    }
    fn evict_oldest_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
        m: MailboxMetadata,
        budget: RetirementBudget,
    ) -> Result<Option<RetirementProgress>, LogError> {
        let bytes: Vec<u8> = c.query_row(
            "SELECT id FROM retained_events WHERE domain=?1 AND conversation=?2 ORDER BY commit_ordinal LIMIT 1",
            params![RELAY_EVENTS.0.as_slice(),conv.as_bytes().as_slice()], |row| row.get(0))?;
        let id = EventId::new(
            bytes
                .try_into()
                .map_err(|_| invalid("invalid eviction id"))?,
        );
        let expires =
            crate::postoffice::opaque::RelayMailbox::short_expiry(conv).unwrap_or_else(|| {
                m.first_seen
                    .saturating_add(crate::postoffice::MAX_RELAY_AGE.as_secs())
            });
        c.execute(
            "INSERT OR REPLACE INTO relay_pressure_retired(id,expires) VALUES(?1,?2)",
            params![
                id.as_bytes().as_slice(),
                i64::try_from(expires).unwrap_or(i64::MAX)
            ],
        )?;
        c.execute("DELETE FROM relay_pressure_retired WHERE rowid<=(SELECT MAX(rowid) FROM relay_pressure_retired)-4096",[])?;
        // The last envelope uses the existing resumable scope finalizer.
        if m.retained.count == 1 {
            return Ok(None);
        }
        let mut progress = self.repository.evict_relay_head_on(c, conv, &id)?;
        if progress.work_bytes > budget.bytes {
            progress.oversized_body_bytes = Some(progress.deleted_body_bytes);
        }
        inventory::retire_on(c, conv)?;
        fault_cut(c, "reclaim")?;
        Ok(Some(progress))
    }
    fn notice_pressure_on(&self, c: &Connection) -> Result<u64, LogError> {
        let charge = self.repository.domain_charge_on(c)?;
        let reserved = crate::postoffice::plain_custody::PlainCustody::reserved_on(c)?;
        if self.limits.needs_drain(charge, reserved) {
            self.request_drain_on(c)?;
        }
        Ok(reserved)
    }
    pub(crate) fn next_work_at(&self, now: u64) -> Result<RelayWork, LogError> {
        self.policy_transaction(now, |c, cutoff| {
            self.notice_pressure_on(c)?;
            let pending = self.pending_on(c)?;
            if let Some(conv) = pending {
                let m = self
                    .mailbox_on(c, &conv)?
                    .ok_or_else(|| invalid("pending relay arrival missing"))?;
                if !m.retained.retiring {
                    return Err(invalid("pending relay scope is active"));
                }
            }
            let expired = self.expired_on(c, cutoff, now)?;
            if let Some(conv) = expired {
                self.mailbox_on(c, &conv)?
                    .ok_or_else(|| invalid("expired candidate arrival missing"))?;
            }
            let retired: Option<u64> = c
                .prepare_cached("SELECT MIN(expires) FROM relay_pressure_retired")?
                .query_row([], |r| r.get(0))?;
            Ok(RelayWork {
                next_expiry: [
                    retired,
                    self.short_scope_on(c, None, u64::MAX)?
                        .as_ref()
                        .and_then(crate::postoffice::opaque::RelayMailbox::short_expiry)
                        .map(crate::postoffice::custody_sweep_at),
                    self.next_arrival_on(c, cutoff)?.and_then(|first| {
                        first.checked_add(super::super::super::MAX_RELAY_AGE.as_secs())
                    }),
                ]
                .into_iter()
                .flatten()
                .min(),
                pending_retirement: pending.is_some(),
                expired: expired.is_some() || retired.is_some_and(|at| at <= now),
                drain_requested: self.drain_on(c)?,
            })
        })
    }
    pub(crate) fn maintenance_step_at(
        &self,
        now: u64,
        b: RelayMaintenanceBudget,
    ) -> Result<RelayMaintenanceProgress, LogError> {
        if b.examined < 4
            || b.selected_scopes == 0
            || b.reclaim.auxiliary == 0
            || b.reclaim.edges == 0
            || b.reclaim.vertices == 0
            || b.reclaim.bytes < 256
        {
            return Err(LogError::InvalidPageBudget);
        }
        let started = Instant::now();
        let mut selected_expiry = false;
        let mut p=self.policy_transaction(now,|c,cutoff|{
            let reserved = self.notice_pressure_on(c)?;
            c.execute("DELETE FROM relay_pressure_retired WHERE rowid IN (
                SELECT rowid FROM relay_pressure_retired WHERE expires<=?1 ORDER BY expires LIMIT 64
            )",[i64::try_from(now).unwrap_or(i64::MAX)])?;
            let mut p=RelayMaintenanceProgress::default();
            p.examined+=1;
            let pending=self.pending_on(c)?;
            let token=if let Some(conv)=pending {
                p.examined+=1;
                let m=self.mailbox_on(c,&conv)?.ok_or_else(||invalid("pending arrival missing"))?;
                if !m.retained.retiring{return Err(invalid("pending relay lifecycle changed"))}
                let token=self.repository.resume_retirement_on(c,&conv)?.ok_or_else(||invalid("pending relay job missing"))?;
                Some((conv,token))
            }else{
                p.examined+=1;
                let mut candidate=self.expired_on(c,cutoff,now)?;
                selected_expiry = candidate.is_some();
                if candidate.is_none() && self.drain_on(c)? && !self.drain_satisfied_on(c,reserved)? {
                    p.examined+=1;
                    candidate=self.oldest_on(c)?;
                    if candidate.is_none(){return Err(invalid("relay physical charge lacks reclaimable scope"))}
                }
                if let Some(conv)=candidate {
                    p.examined+=1;
                    let m=self.mailbox_on(c,&conv)?.ok_or_else(||invalid("selected relay arrival missing"))?;
                    if m.retained.retiring{return Err(invalid("active selector chose pending scope"))}
                    if !selected_expiry && matches!(self.admission, RelayAdmission::OpaqueOnly) {
                        p.reclaim = self.evict_oldest_on(c,&conv,m,b.reclaim)?;
                    }
                    p.selected_scopes=1;
                    if p.reclaim.is_some() {
                        None
                    } else {
                    let token=match self.repository.begin_retirement_on(c,&conv)? {
                        RetirementBegin::Started(token)=>token,
                        RetirementBegin::Existing(token)=>{drop(token);return Err(invalid("relay begin and selected lifecycle disagree"))},
                        RetirementBegin::Absent=>return Err(invalid("relay begin and selected lifecycle disagree")),
                    };
                    if c.execute("UPDATE relay_mailboxes SET pending=1 WHERE domain=?1 AND conversation=?2 AND pending=0",params![RELAY_ARRIVALS.as_slice(),conv.as_bytes().as_slice()])?!=1{return Err(invalid("relay begin lost arrival"))}
                    inventory::retire_on(c,&conv)?;
                    fault_cut(c,"begin")?;
                    Some((conv,token))
                    }
                }else{None}
            };
            if let Some((conv,token))=token {
                let progress=self.repository.reclaim_retirement_on(c,&token,b.reclaim)?;
                fault_cut(c,"reclaim")?;
                if progress.complete {
                    // The freshly resumed token was validated before graph work.
                    // Finalization and this exact pending arrival removal share
                    // the same mutex/transaction; recreation cannot interleave.
                    if c.execute("DELETE FROM relay_mailboxes WHERE domain=?1 AND conversation=?2 AND pending=1",params![RELAY_ARRIVALS.as_slice(),conv.as_bytes().as_slice()])?!=1{return Err(invalid("relay finalization lost pending arrival"))}
                    fault_cut(c,"finalize")?;
                }
                p.reclaim=Some(progress);
            }
            if self.drain_on(c)? && self.drain_satisfied_on(c,reserved)? {
                c.execute("UPDATE relay_runtime SET drain_requested=0 WHERE singleton=1 AND drain_requested=1",[])?;
                c.execute("DELETE FROM relay_pressure_target WHERE singleton=1",[])?;
            }
            Ok(p)
        })?;
        p.transaction_latency = Some(started.elapsed());
        // Publish only after the policy transaction (including its commit) succeeded.
        if let Some(counts) = &self.counters {
            if p.selected_scopes != 0 {
                RelayCounters::increment(if selected_expiry {
                    &counts.expired
                } else {
                    &counts.pressure
                });
            }
            if p.reclaim.as_ref().is_some_and(|progress| progress.complete) {
                RelayCounters::increment(&counts.retired);
            }
        }
        Ok(p)
    }
}

#[cfg(test)]
mod tests;
