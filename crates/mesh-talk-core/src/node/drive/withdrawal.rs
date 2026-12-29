//! A withdrawal follows a specific hosting relationship. The source can never
//! name a local file, and a receipt confirms catalog removal, not secure erasure.
use super::*;
use crate::identity::device::PublicIdentity;

#[derive(Serialize)]
pub struct ArchiveHost {
    id: String,
    device: String,
    withdrawn: bool,
    confirmed: bool,
}

pub(super) fn inventory(
    c: &Connection,
    owner: &str,
    group: &str,
    page: &mut DrivePage,
) -> Result<(), LogError> {
    let ids = serde_json::to_string(&page.entries.iter().map(|e| &e.id).collect::<Vec<_>>())
        .map_err(|_| reject("Invalid archive page"))?;
    let mut tracked = c.prepare(
        "SELECT id,registered FROM drive_origin_v1 WHERE owner=?1 AND id IN (SELECT value FROM json_each(?2))",
    )?;
    for row in tracked.query_map(params![owner, ids], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
    })? {
        let (id, registered) = row?;
        if !registered {
            page.archive_waiting.push(id.clone());
        }
        page.archive_links.push(id);
    }
    let mut hosts = c.prepare(
        "SELECT id,device,0,confirmed FROM drive_follower_v1
         WHERE owner=?1 AND id IN (SELECT value FROM json_each(?2))
         UNION ALL SELECT id,device,1,confirmed FROM (
            SELECT f.id,f.device,f.confirmed FROM drive_follower_v1 f
            JOIN drive_withdrawn_v1 w USING(owner,id)
            WHERE f.owner=?1 AND (?3='' OR w.space=?3)
            ORDER BY f.confirmed,w.withdrawn DESC,f.id,f.device LIMIT 100
         )",
    )?;
    page.archive_hosts = hosts
        .query_map(params![owner, ids, group], |r| {
            Ok(ArchiveHost {
                id: r.get(0)?,
                device: r.get(1)?,
                withdrawn: r.get(2)?,
                confirmed: r.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(())
}

fn erase(
    c: &Connection,
    owner: &str,
    id: &str,
    group: &str,
    withdraw: bool,
) -> Result<(), LogError> {
    if withdraw {
        let now = super::super::node::now_millis() as i64;
        // Reclaim only settled history. Pending notices must survive a restart.
        c.execute(
            "DELETE FROM drive_withdrawn_v1 WHERE owner=?1 AND withdrawn<?2
            AND NOT EXISTS(SELECT 1 FROM drive_follower_v1 f WHERE f.owner=?1
                AND f.id=drive_withdrawn_v1.id AND confirmed=0)",
            params![owner, now - 90 * 86_400_000],
        )?;
        c.execute(
            "DELETE FROM drive_follower_v1 WHERE owner=?1 AND confirmed=1 AND NOT EXISTS(
            SELECT 1 FROM drive_withdrawn_v1 w WHERE w.owner=?1 AND w.id=drive_follower_v1.id)",
            [owner],
        )?;
        if c.execute(
            "INSERT INTO drive_withdrawn_v1 SELECT owner,id,space,digest,?4
            FROM drive_archive_v1 WHERE owner=?1 AND id=?2 AND space=?3
            AND (SELECT count(*) FROM drive_withdrawn_v1 WHERE owner=?1)<8192",
            params![owner, id, group, now],
        )? != 1
        {
            return Err(reject("Archive missing or withdrawal history full"));
        }
    } else {
        c.execute(
            "DELETE FROM drive_follower_v1 WHERE owner=? AND id=?",
            params![owner, id],
        )?;
    }
    if c.execute(
        "DELETE FROM drive_archive_v1 WHERE owner=? AND id=? AND space=?",
        params![owner, id, group],
    )? != 1
    {
        return Err(LogError::StaleCursor);
    }
    c.execute(
        "DELETE FROM drive_origin_v1 WHERE owner=? AND id=?",
        params![owner, id],
    )?;
    c.execute(
        "INSERT INTO drive_pending_v1 VALUES(?,?,'')",
        params![owner, id],
    )?;
    Ok(())
}

impl Node {
    pub fn drive_archive_retain(
        &self,
        group: &str,
        path: &Path,
        source: &DriveSource,
        mut guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<DrivePage, NodeError> {
        if source.source == "office" || Uuid::parse_str(&source.id).is_err() {
            return Err(invalid("Invalid group source"));
        }
        let page = self.archive_import(group, path, Some(source), &mut guard)?;
        self.archive_changed.notify_one();
        Ok(page)
    }

    pub(super) fn archive_remove(
        &self,
        group: &str,
        id: &str,
        withdraw: bool,
    ) -> Result<(), NodeError> {
        if withdraw {
            self.require_drive_group(group)?;
        }
        self.drive_read(|_, _| Ok(()))?;
        self.storage.database().transaction(|c| {
            self.storage.check_participant_account_on(c)?;
            let owner = self.account_id();
            if withdraw
                && c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM drive_origin_v1 WHERE owner=? AND id=?)",
                    params![owner, id],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(reject("Only the publisher can withdraw"));
            }
            erase(c, &owner, id, group, withdraw)
        })?;
        self.archive_changed.notify_one();
        Ok(())
    }

    pub(super) fn archive_notice(
        &self,
        reader: &str,
        public: &PublicIdentity,
        request: Request,
    ) -> Result<&'static [u8], NodeError> {
        let follow = matches!(request, Request::Follow(..));
        let (Request::Follow(group, id, hash) | Request::Withdraw(group, id, hash)) = request
        else {
            return Err(invalid("Invalid notice"));
        };
        let digest: [u8; 32] = hex::decode(hash)
            .ok()
            .and_then(|v| v.try_into().ok())
            .ok_or_else(|| invalid("Invalid digest"))?;
        if Uuid::parse_str(&id).is_err() || !self.archive_member(reader, public, &group)? {
            return Err(invalid("Current member required"));
        }
        self.drive_read(|_, _| Ok(()))?;
        let device = public.user_id();
        if follow {
            return Ok(self.storage.database().transaction(|c| {
                self.storage.check_participant_account_on(c)?;
                let owner = self.account_id();
                let args = params![owner,id,group,digest];
                let retired = "SELECT EXISTS(SELECT 1 FROM drive_withdrawn_v1
                    WHERE owner=? AND id=? AND space=? AND digest=?)";
                if c.query_row(retired,args,|r|r.get::<_,bool>(0))? {
                    return Ok(b"withdrawn".as_slice());
                }
                let active = "SELECT EXISTS(SELECT 1 FROM drive_served_archive_v1
                    WHERE owner=? AND id=? AND space=? AND digest=?)";
                if !c.query_row(active,args,|r|r.get::<_,bool>(0))? {
                    // A group-scoped personal grant can be copied, but has no
                    // archive publication to follow or revoke on other devices.
                    let personal = "SELECT EXISTS(SELECT 1 FROM drive_v1 d JOIN drive_grant_v1 g
                        USING(owner,id) WHERE d.owner=? AND d.id=? AND g.account=? AND d.digest=?
                        AND d.trash=0 AND g.expires>?)";
                    let key=params![owner,id,group,digest,super::super::node::now_millis() as i64];
                    if c.query_row(personal,key,|r|r.get::<_,bool>(0))? {
                        return Ok(b"personal".as_slice());
                    }
                    return Err(LogError::StaleCursor);
                }
                let key = params![owner,id,reader,device];
                let register = "INSERT OR IGNORE INTO drive_follower_v1(owner,id,account,device)
                    SELECT ?1,?2,?3,?4 WHERE (SELECT count(*) FROM drive_follower_v1 WHERE owner=?1)<8192
                    AND (SELECT count(*) FROM drive_follower_v1 WHERE owner=?1 AND id=?2)<128";
                c.execute(register,key)?;
                let tracked = "SELECT EXISTS(SELECT 1 FROM drive_follower_v1
                    WHERE owner=? AND id=? AND account=? AND device=?)";
                if !c.query_row(tracked,key,|r|r.get::<_,bool>(0))? {
                    return Err(reject("Group host limit reached"));
                }
                Ok(b"registered".as_slice())
            })?);
        }
        self.apply_withdrawal(reader, &device, &group, &id, &digest)?;
        Ok(b"removed")
    }

    pub(super) fn apply_withdrawal(
        &self,
        source: &str,
        device: &str,
        group: &str,
        remote: &str,
        digest: &[u8; 32],
    ) -> Result<(), NodeError> {
        let sql = "SELECT a.id FROM drive_archive_v1 a JOIN drive_origin_v1 o USING(owner,id)
            WHERE a.owner=? AND o.source=? AND o.device=? AND o.remote=? AND a.space=? AND a.digest=? LIMIT 33";
        let ids = self.storage.database().transaction(|c| {
            self.storage.check_participant_account_on(c)?;
            let owner = self.account_id();
            let mut q = c.prepare(sql)?;
            let key = params![owner, source, device, remote, group, digest];
            let ids = q
                .query_map(key, |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for id in ids.iter().take(32) {
                erase(c, &owner, id, group, true)?;
            }
            Ok(ids)
        })?;
        if !ids.is_empty() {
            self.archive_changed.notify_one();
            for id in ids.iter().take(32) {
                self.drive_remove_pending(id)?;
            }
        }
        if ids.len() > 32 {
            return Err(invalid("More copies remain"));
        }
        Ok(())
    }
}
