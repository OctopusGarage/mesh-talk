//! File receive discovery and fair retries. Signed bodies remain in the event
//! repository; committed file evidence is the sole completion authority.
use super::indexed::{IndexedFileBook, blob, invalid};
use crate::eventlog::{
    Author, ConversationId, Event, EventId, EventKind, LogError, repository::CommittedHeader,
};
use crate::storage::profile::participant::event_ownership::{self, ParticipantEventOwner};
use rusqlite::{Connection, params};

// A small blocked queue must not write durable tickets just to take another
// fair turn. Retain IDs only; larger populations keep the indexed SQL owner.
const RUNTIME_ORDER_LIMIT: usize = 128;
struct PendingReceive {
    id: EventId,
    conversation: ConversationId,
    bytes: i64,
    done: bool,
}
fn runtime_queue(
    c: &Connection,
    account: &[u8; 32],
    selecting: Option<ConversationId>,
) -> Result<Option<Vec<PendingReceive>>, LogError> {
    // Scheduling needs every ticket, but only the selected conversation
    // can retire completed rows. NULL skips all completion probes.
    let mut statement = c.prepare_cached(
        "SELECT p.event,p.conversation,p.bytes,
                CASE WHEN p.conversation=?3 THEN EXISTS(
                    SELECT 1 FROM file_book_processed d
                    WHERE d.account=p.account AND d.event=p.event
                ) ELSE 0 END
         FROM file_receive_pending p WHERE p.account=?1 ORDER BY ticket,event LIMIT ?2",
    )?;
    let mut found = statement.query(params![
        account.as_slice(),
        (RUNTIME_ORDER_LIMIT + 1) as i64,
        selecting.as_ref().map(|id| id.as_bytes().as_slice()),
    ])?;
    let mut pending = Vec::new();
    while let Some(row) = found.next()? {
        pending.push(PendingReceive {
            id: EventId::new(blob(row, 0)?),
            conversation: ConversationId::new(blob(row, 1)?),
            bytes: row.get(2)?,
            done: row.get(3)?,
        });
    }
    Ok((pending.len() <= RUNTIME_ORDER_LIMIT).then_some(pending))
}
fn reconcile_order(previous: &[EventId], pending: &[PendingReceive]) -> Vec<EventId> {
    let mut order = Vec::with_capacity(pending.len());
    // The primary key makes the pending IDs unique. A new queue or
    // unchanged ticket order needs no per-ID membership scans.
    let ids = pending.iter().map(|row| row.id);
    if previous.is_empty() || previous.iter().copied().eq(ids.clone()) {
        order.extend(ids);
        return order;
    }
    order.extend(
        previous
            .iter()
            .copied()
            .filter(|id| pending.iter().any(|row| row.id == *id)),
    );
    if order.len() == pending.len() {
        return order;
    }
    for row in pending {
        if !order.contains(&row.id) {
            order.push(row.id);
        }
    }
    order
}

const SCHEMA: &str = "
CREATE TABLE file_receive_scan(account BLOB PRIMARY KEY CHECK(length(account)=32),after_commit INTEGER CHECK(after_commit IS NULL OR after_commit>=0),next_ticket INTEGER NOT NULL CHECK(typeof(next_ticket)='integer' AND next_ticket>0)) WITHOUT ROWID;
CREATE TABLE file_receive_pending(account BLOB NOT NULL CHECK(length(account)=32),event BLOB NOT NULL CHECK(length(event)=32),conversation BLOB NOT NULL CHECK(length(conversation)=32),bytes INTEGER NOT NULL CHECK(bytes>=0),ticket INTEGER NOT NULL CHECK(typeof(ticket)='integer' AND ticket>0),PRIMARY KEY(account,event)) WITHOUT ROWID;
CREATE INDEX file_receive_turn ON file_receive_pending(account,ticket,event);
CREATE INDEX file_receive_conversation_turn ON file_receive_pending(account,conversation,ticket,event);
";

pub(super) fn initialize_on(c: &Connection, account: &[u8; 32]) -> Result<(), LogError> {
    let exists: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='file_receive_scan')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        c.execute_batch(SCHEMA)?;
    }
    crate::storage::profile::manifest::validate_ddl(c, SCHEMA)?;
    c.execute(
        "INSERT OR IGNORE INTO file_receive_scan VALUES(?1,NULL,1)",
        [account.as_slice()],
    )?;
    Ok(())
}
impl IndexedFileBook {
    fn check_receive_owner(&self, c: &Connection) -> Result<&ParticipantEventOwner, LogError> {
        let owner = self.receive_owner.as_ref().ok_or(LogError::StaleCursor)?;
        event_ownership::check_event_owner_on(c, owner)?;
        Ok(owner)
    }

    #[cfg(test)]
    pub(crate) fn receive_after(&self) -> Result<Option<i64>, LogError> {
        self.receive_scan().map(|(after, _)| after)
    }

    /// Observe the account cursor and participant commit index together.
    /// A missing cursor or stale owner must never look like an empty tail.
    pub(crate) fn receive_scan(&self) -> Result<(Option<i64>, bool), LogError> {
        self.profile.database().read(|c| {
            self.check_receive_owner(c)?;
            let mut scan = c.prepare_cached(
                "SELECT s.after_commit, EXISTS(
                    SELECT 1 FROM retained_events e
                    WHERE e.domain=?2 AND e.commit_ordinal>COALESCE(s.after_commit,-1)
                 ) FROM file_receive_scan s WHERE s.account=?1",
            )?;
            let (after, pending): (Option<i64>, bool) = scan.query_row(
                params![self.account.as_slice(), event_ownership::DOMAIN.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if after.is_some_and(|n| n < 0) {
                return Err(LogError::InvalidPageBudget);
            }
            Ok((after, pending))
        })
    }
    pub(crate) fn discover_receives(
        &self,
        after: Option<i64>,
        rows: &[CommittedHeader],
        own: Author,
    ) -> Result<(), LogError> {
        if rows.len() > 128
            || after.is_some_and(|n| n < 0)
            || rows
                .windows(2)
                .any(|pair| pair[0].ordinal >= pair[1].ordinal)
            || rows
                .first()
                .is_some_and(|row| row.ordinal <= after.unwrap_or(-1))
        {
            return Err(LogError::InvalidPageBudget);
        }
        self.profile.database().transaction(|c| {
            self.check_receive_owner(c)?;
            let (current,mut ticket):(Option<i64>,i64)=c.query_row("SELECT after_commit,next_ticket FROM file_receive_scan WHERE account=?1",[self.account.as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;
            // Concurrent live and catch-up readers may have fetched the same
            // page. Only the current owner can acknowledge an already committed
            // prefix. A rewind or a partially covered page still needs a retry.
            if current != after {
                if current > after && rows.last().is_none_or(|last| Some(last.ordinal) <= current) {
                    return Ok(());
                }
                return Err(LogError::StaleCursor);
            }
            for row in rows {
                if !row.active || row.header.kind!=EventKind::FileManifest || row.header.author==own {continue;}
                if !event_ownership::participant_event_owned_on(c, self.check_receive_owner(c)?, row.ordinal)? { continue; }
                let bytes=i64::try_from(row.header.stored_bytes).map_err(|_|LogError::RepositoryCounterExhausted)?;
                let inserted=c.execute("INSERT OR IGNORE INTO file_receive_pending SELECT ?1,?2,?3,?4,?5 WHERE NOT EXISTS(SELECT 1 FROM file_book_processed WHERE account=?1 AND event=?2)",params![self.account.as_slice(),row.header.id.as_bytes().as_slice(),row.header.conversation.as_bytes().as_slice(),bytes,ticket])?;
                if inserted!=0 {ticket=ticket.checked_add(1).ok_or(LogError::RepositoryCounterExhausted)?;}
            }
            if let Some(last)=rows.last() {c.execute("UPDATE file_receive_scan SET after_commit=?1,next_ticket=?2 WHERE account=?3",params![last.ordinal,ticket,self.account.as_slice()])?;}
            Ok(())
        })
    }
    /// Admit rows and decoded allocation cost before the first payload read.
    /// An oversized legal event retains its turn and returns an explicit budget
    /// error when no candidate fits; size never becomes processing evidence.
    pub(crate) fn receive_candidates(
        &self,
        conversation: ConversationId,
        rows: usize,
        bytes: usize,
    ) -> Result<Vec<EventId>, LogError> {
        if rows == 0 || rows > 128 || bytes == 0 || bytes > 8 * 1024 * 1024 {
            return Err(LogError::InvalidPageBudget);
        }
        // Lock order is schedule -> profile. No profile callback acquires the
        // scheduling owner. Publish rotation only after the SQL operation succeeds.
        // A quiet direct or receipt exchange can visit a scope with no file
        // work while unrelated transfers are blocked. Use the conversation
        // index before loading or rotating the shared pending queue.
        let pending = self.profile.database().read(|c| {
            self.check_receive_owner(c)?;
            let mut query = c.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM file_receive_pending WHERE account=?1 AND conversation=?2)",
            )?;
            query.query_row(params![self.account.as_slice(), conversation.as_bytes().as_slice()], |row| row.get::<_, bool>(0)).map_err(Into::into)
        })?;
        if !pending {
            return Ok(Vec::new());
        }
        let mut runtime = self.receive_order.lock().expect("file receive order");
        let small = self.profile.database().transaction(|c| {
            self.check_receive_owner(c)?;
            let Some(pending) = runtime_queue(c, &self.account, Some(conversation))? else {
                return Ok(None);
            };
            let mut order = reconcile_order(&runtime, &pending);
            let candidates: Vec<_> = order
                .iter()
                .filter_map(|id| {
                    pending
                        .iter()
                        .find(|row| row.id == *id && row.conversation == conversation)
                })
                .take(rows)
                .collect();
            let mut selected = Vec::new();
            let mut unfinished = Vec::new();
            let mut used = 0usize;
            let mut required: Option<usize> = None;
            for row in &candidates {
                if row.done {
                    c.execute(
                        "DELETE FROM file_receive_pending WHERE account=?1 AND event=?2",
                        params![self.account.as_slice(), row.id.as_bytes().as_slice()],
                    )?;
                    continue;
                }
                let cost = usize::try_from(row.bytes)
                    .ok()
                    .and_then(|n| n.checked_mul(3))
                    .and_then(|n| n.checked_add(std::mem::size_of::<Event>()))
                    .ok_or_else(|| invalid("invalid file receive allocation cost"))?;
                if used.checked_add(cost).is_some_and(|n| n <= bytes) {
                    used += cost;
                    selected.push(row.id);
                } else {
                    required = Some(required.map_or(cost, |old| old.min(cost)));
                }
                unfinished.push(row.id);
            }
            order.retain(|id| !candidates.iter().any(|row| row.id == *id));
            order.extend(unfinished);
            Ok(Some((selected, required, order)))
        })?;
        if let Some((selected, required, order)) = small {
            *runtime = order;
            if selected.is_empty()
                && let Some(required) = required
            {
                return Err(LogError::PageBudgetTooSmall { required });
            }
            return Ok(selected);
        }
        runtime.clear();
        drop(runtime);
        let (selected,required)=self.profile.database().transaction(|c| {
            self.check_receive_owner(c)?;
            let mut statement=c.prepare_cached("SELECT p.event,p.bytes,EXISTS(SELECT 1 FROM file_book_processed d WHERE d.account=p.account AND d.event=p.event),p.ticket FROM file_receive_pending p WHERE p.account=?1 AND p.conversation=?2 ORDER BY ticket,event LIMIT ?3")?;
            let mut found=statement.query(params![self.account.as_slice(),conversation.as_bytes().as_slice(),rows as i64])?;
            let mut candidates=Vec::new();let mut used=0usize;let mut required:Option<usize>=None;
            while let Some(row)=found.next()? {
                let id=EventId::new(blob(row,0)?);let done:bool=row.get(2)?;
                let size:i64=row.get(1)?;
                let cost=usize::try_from(size).ok().and_then(|n|n.checked_mul(3)).and_then(|n|n.checked_add(std::mem::size_of::<Event>())).ok_or_else(||invalid("invalid file receive allocation cost"))?;
                let admitted=!done && used.checked_add(cost).is_some_and(|n|n<=bytes);
                if admitted {used+=cost;} else if !done {required=Some(required.map_or(cost,|old|old.min(cost)));}
                candidates.push((id,row.get::<_,i64>(3)?,done,admitted));
            }
            drop(found);drop(statement);
            for (id,_,done,_) in &candidates {
                if *done {c.execute("DELETE FROM file_receive_pending WHERE account=?1 AND event=?2",params![self.account.as_slice(),id.as_bytes().as_slice()])?;}
            }
            let unfinished:Vec<_>=candidates.iter().filter(|(_,_,done,_)| !done).collect();
            // Renumbering an exact global suffix cannot change any fair turn.
            // Compare the whole bounded suffix, not only its final ticket: a
            // different conversation can lie between this page's candidates.
            let unchanged_tail=if let Some((first,ticket,_,_))=unfinished.first()
                && unfinished.iter().all(|(_,_,_,admitted)| *admitted)
            {
                let mut statement=c.prepare_cached("SELECT event FROM file_receive_pending WHERE account=?1 AND (ticket,event)>=(?2,?3) ORDER BY ticket,event LIMIT ?4")?;
                let mut found=statement.query(params![self.account.as_slice(),ticket,first.as_bytes().as_slice(),(unfinished.len()+1) as i64])?;
                let mut suffix=Vec::new();
                while let Some(row)=found.next()? {suffix.push(EventId::new(blob(row,0)?));}
                suffix.iter().eq(unfinished.iter().map(|(id,_,_,_)| id))
            } else {false};
            let mut ticket:i64=c.query_row("SELECT next_ticket FROM file_receive_scan WHERE account=?1",[self.account.as_slice()],|r|r.get(0))?;
            let initial_ticket=ticket;
            let mut selected=Vec::new();
            for (id,_,done,admitted) in candidates {
                if !done {
                    if !unchanged_tail {
                        c.execute("UPDATE file_receive_pending SET ticket=?1 WHERE account=?2 AND event=?3",params![ticket,self.account.as_slice(),id.as_bytes().as_slice()])?;
                        ticket=ticket.checked_add(1).ok_or(LogError::RepositoryCounterExhausted)?;
                    }
                    if admitted {selected.push(id);}
                }
            }
            if ticket!=initial_ticket {
                c.execute("UPDATE file_receive_scan SET next_ticket=?1 WHERE account=?2",params![ticket,self.account.as_slice()])?;
            }
            Ok((selected,required))
        })?;
        if selected.is_empty()
            && let Some(required) = required
        {
            return Err(LogError::PageBudgetTooSmall { required });
        }
        Ok(selected)
    }
    /// Select a fixed prefix before deduplicating, so a large pending population
    /// cannot require an all-conversation aggregate or allocation.
    pub(crate) fn receive_conversations(&self) -> Result<Vec<ConversationId>, LogError> {
        let mut runtime = self.receive_order.lock().expect("file receive order");
        let small = self.profile.database().read(|c| {
            self.check_receive_owner(c)?;
            let Some(pending) = runtime_queue(c, &self.account, None)? else {
                return Ok(None);
            };
            let order = reconcile_order(&runtime, &pending);
            let mut selected = Vec::new();
            for id in order.iter().take(8) {
                let conversation = pending
                    .iter()
                    .find(|row| row.id == *id)
                    .expect("reconciled receive order")
                    .conversation;
                if !selected.contains(&conversation) {
                    selected.push(conversation);
                }
            }
            Ok(Some((selected, order)))
        })?;
        if let Some((selected, order)) = small {
            *runtime = order;
            return Ok(selected);
        }
        runtime.clear();
        drop(runtime);
        self.profile.database().read(|c| {
            self.check_receive_owner(c)?;
            let mut statement=c.prepare_cached("SELECT conversation FROM file_receive_pending WHERE account=?1 ORDER BY ticket,event LIMIT 8")?;
            let mut rows=statement.query([self.account.as_slice()])?;let mut selected=Vec::new();
            while let Some(row)=rows.next()? {let conversation=ConversationId::new(blob(row,0)?);if !selected.contains(&conversation) {selected.push(conversation);}}
            Ok(selected)
        })
    }
    pub(crate) fn forget_receive(&self, id: EventId) -> Result<(), LogError> {
        self.profile.database().transaction(|c| {
            self.check_receive_owner(c)?;
            c.execute(
                "DELETE FROM file_receive_pending WHERE account=?1 AND event=?2",
                params![self.account.as_slice(), id.as_bytes().as_slice()],
            )?;
            Ok(())
        })
    }
}
