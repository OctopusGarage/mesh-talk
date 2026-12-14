//! Opt-in placement. Persist the eligible device set at enrollment, never
//! expand it implicitly when discovery or the list of local pins changes.
use super::*;
static PLACEMENT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) fn configure(
    c: &Connection,
    owner: &str,
    id: &str,
    revision: i64,
    enabled: bool,
) -> Result<(), LogError> {
    if !c.query_row("SELECT EXISTS(SELECT 1 FROM drive_v1 WHERE owner=? AND id=? AND revision=? AND secret IS NOT NULL AND trash=0)",params![owner,id,revision],|r|r.get::<_,bool>(0))?{return Err(LogError::StaleCursor);}
    c.execute(
        "DELETE FROM drive_policy_v1 WHERE owner=? AND id=?",
        params![owner, id],
    )?;
    if enabled {
        let count: i64 = c.query_row(
            "SELECT count(DISTINCT id) FROM drive_policy_v1 WHERE owner=?",
            [owner],
            |r| r.get(0),
        )?;
        if count >= 128 {
            return Err(reject("Automatic placement limit reached"));
        }
        if c.execute(
            "INSERT INTO drive_policy_v1 SELECT owner,?,device FROM drive_store_v1 WHERE owner=?",
            params![id, owner],
        )? < 2
        {
            return Err(reject("Add at least two storage nodes first"));
        }
    }
    Ok(())
}

pub(super) fn status(c: &Connection, owner: &str) -> Result<Vec<(String, u32)>, LogError> {
    let mut stmt = c.prepare(
        "SELECT p.id,count(r.office) FROM drive_policy_v1 p
        LEFT JOIN drive_replica_v1 r ON r.owner=p.owner AND r.id=p.id AND r.office=p.device
        WHERE p.owner=? GROUP BY p.id ORDER BY p.id",
    )?;
    Ok(stmt
        .query_map([owner], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?)
}

impl Node {
    pub async fn drive_place(
        &self,
        id: &str,
        revision: i64,
        mut guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        let _permit = PLACEMENT
            .try_lock()
            .map_err(|_| NodeError::RequestConflict)?;
        self.drive_object(id, revision)?;
        let (mut have, candidates) = self.drive_read(|c, owner| {
            let count = status(c, owner)?
                .into_iter()
                .find(|(k, _)| k == id)
                .ok_or(LogError::StaleCursor)?
                .1;
            let mut stmt = c.prepare(
                "SELECT p.device FROM drive_policy_v1 p
                JOIN drive_store_v1 s ON s.owner=p.owner AND s.device=p.device
                WHERE p.owner=? AND p.id=? AND NOT EXISTS(SELECT 1 FROM drive_replica_v1 r
                    WHERE r.owner=p.owner AND r.id=p.id AND r.office=p.device)
                ORDER BY p.device LIMIT 16",
            )?;
            Ok((
                count,
                stmt.query_map(params![owner, id], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        })?;
        for device in candidates {
            if have >= 2 {
                break;
            }
            guard(&mut || Ok(()))?;
            let current = || {
                self.drive_read(|c,owner|Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM drive_policy_v1 WHERE owner=? AND id=? AND device=?)",params![owner,id,device],|r|r.get::<_,bool>(0))?))
            };
            if !current()? {
                return Err(NodeError::RequestConflict);
            }
            if self
                .drive_replica(&device, id, revision, ReplicaAction::Retain, &mut guard)
                .await
                .is_ok()
            {
                have += 1;
            }
        }
        if have < 2 {
            return Err(invalid(
                "Some storage nodes unavailable. Placement will retry on the next visit.",
            ));
        }
        Ok(())
    }
}
