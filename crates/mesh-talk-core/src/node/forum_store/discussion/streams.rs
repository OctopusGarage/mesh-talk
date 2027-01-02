//! Carrying reuses the verified graph. Page distinct actors before exposing
//! any per-actor history, so exclusions cannot create holes in a prefix.
use super::*;
use std::collections::{BTreeMap, VecDeque};

impl ForumStore {
    pub(in crate::node) fn carried_streams(
        &self,
        grant: &Id,
        recipient: &Id,
        after: Option<Id>,
    ) -> Result<(Vec<(Id, Cursor)>, bool)> {
        let (mut streams, mut more) = self.read(|db| {
            self.grant_on(db, grant)?;
            current(self.choices_on(db, grant)?.carry)?;
            let mut q = db.prepare_cached(
                "SELECT actor FROM forum_actor f
                 WHERE account=?1 AND grant_id=?2 AND actor>?3 AND actor<>?1 AND actor<>?4
                 AND EXISTS(SELECT 1 FROM forum_action a WHERE a.account=f.account
                  AND a.grant_id=f.grant_id AND a.actor=f.actor AND a.state=1)
                 ORDER BY actor LIMIT ?5",
            )?;
            let mut streams = Vec::new();
            let mut more = false;
            for row in q.query_map(
                params![
                    self.account,
                    grant,
                    after.unwrap_or_default(),
                    recipient,
                    PAGE_SIZE as i64 + 1
                ],
                |r| r.get::<_, Id>(0),
            )? {
                let actor = row?;
                if streams.len() == PAGE_SIZE {
                    more = true;
                    break;
                }
                let tip = self.tip_on(db, &self.stream_key(grant, &actor))?;
                streams.push((actor, tip));
            }
            Ok((streams, more))
        })?;
        // Only older profiles lack a journal. Build at most one actor on
        // demand on the profile worker, never at startup or in send_if.
        if let Some(i) = streams.iter().position(|(_, t)| t.ordinal == 0) {
            let actor = streams[i].0;
            streams[i].1 = self.write(|db| {
                self.grant_on(db, grant)?;
                current(self.choices_on(db, grant)?.carry)?;
                self.index_retained_actor(db, grant, &actor)
            })?;
            more |= streams.len() > i + 1;
            streams.truncate(i + 1);
        }
        Ok((streams, more))
    }

    fn index_retained_actor(&self, db: &Connection, grant: &Id, actor: &Id) -> Result<Cursor> {
        let key = self.stream_key(grant, actor);
        let previous = self.tip_on(db, &key)?;
        if previous.ordinal != 0 {
            return Ok(previous);
        }
        // Insertion order can place an early cancellation before its parents.
        // Only the admitted vote/delete edges constrain publication order.
        let mut q = db.prepare_cached(
            "SELECT a.id,e.parent FROM forum_action a LEFT JOIN forum_edge e
             ON a.account=e.account AND a.id=e.child
             WHERE a.account=?1 AND a.grant_id=?2 AND a.actor=?3 AND a.state=1
             ORDER BY a.seq",
        )?;
        let mut degree = BTreeMap::<Id, usize>::new();
        let mut children = BTreeMap::<Id, Vec<Id>>::new();
        let mut ready = VecDeque::new();
        let mut rows = q.query(params![self.account, grant, actor])?;
        while let Some(row) = rows.next()? {
            let id: Id = row.get(0)?;
            let count = degree.entry(id).or_default();
            if let Some(parent) = row.get::<_, Option<Id>>(1)? {
                *count += 1;
                children.entry(parent).or_default().push(id);
            } else {
                ready.push_back(id);
            }
        }
        while let Some(id) = ready.pop_front() {
            self.append_history(db, &key, &id)?;
            if let Some(dependents) = children.remove(&id) {
                for child in dependents {
                    let count = degree.get_mut(&child).ok_or(LogError::CorruptId)?;
                    *count -= 1;
                    if *count == 0 {
                        ready.push_back(child);
                    }
                }
            }
        }
        let tip = self.tip_on(db, &key)?;
        if tip.ordinal == 0 || tip.ordinal as usize != degree.len() {
            return Err(LogError::CorruptId);
        }
        Ok(tip)
    }
}
