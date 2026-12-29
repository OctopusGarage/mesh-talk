//! Version history retains immutable bodies. Swapping the head is one SQL
//! transaction. An old share can never follow a replacement or a rollback.
use super::*;

pub(super) fn list(
    c: &Connection,
    owner: &str,
    id: &str,
    revision: i64,
) -> Result<DrivePage, LogError> {
    let sql = "SELECT name FROM drive_v1 WHERE owner=? AND id=? AND revision=? AND trash=0 AND secret IS NOT NULL";
    let name: String = c.query_row(sql, params![owner, id, revision], |r| r.get(0))?;
    let sql = "SELECT id,revision,size,modified FROM drive_version_v1 WHERE owner=? AND head=? ORDER BY revision DESC LIMIT 32";
    let mut stmt = c.prepare(sql)?;
    let versions = stmt.query_map(params![owner, id], |row| {
        Ok(DriveEntry {
            publication: None,
            sha256: None,
            access_mask: 0,
            name: name.clone(),
            id: row.get(0)?,
            revision: row.get(1)?,
            size: nonnegative(row, 2)?,
            modified: row.get(3)?,
            parent: String::new(),
            folder: false,
            shared: false,
            replicas: 0,
        })
    })?;
    Ok(DrivePage {
        entries: versions.collect::<Result<Vec<_>, _>>()?,
        ..Default::default()
    })
}

fn replace(
    c: &Connection,
    owner: &str,
    id: &str,
    revision: i64,
    next: &Object,
    restoring: bool,
) -> Result<(), LogError> {
    let new = next.id.to_string();
    c.execute(
        "DELETE FROM drive_policy_v1 WHERE owner=? AND id=?",
        params![owner, id],
    )?;
    let sql = "SELECT EXISTS(SELECT 1 FROM drive_replica_v1 WHERE owner=? AND id=?)";
    if c.query_row(sql, params![owner, id], |r| r.get::<_, bool>(0))? {
        return Err(reject(
            "Release office copies before changing the current version",
        ));
    }
    if restoring {
        let sql = "DELETE FROM drive_version_v1 WHERE owner=? AND head=? AND id=? AND digest=?";
        if c.execute(sql, params![owner, id, new, next.digest])? != 1 {
            return Err(LogError::StaleCursor);
        }
    } else {
        let sql = "SELECT count(*),coalesce(sum(head=?),0) FROM drive_version_v1 WHERE owner=?";
        let (total, history): (i64, i64) =
            c.query_row(sql, params![id, owner], |r| Ok((r.get(0)?, r.get(1)?)))?;
        if history >= 32 || total >= 4096 {
            return Err(reject("Delete an older version to free history space"));
        }
        catalog::finish_reservation(c, owner, &new)?;
    }
    c.execute(
        "UPDATE drive_version_v1 SET head=? WHERE owner=? AND head=?",
        params![new, owner, id],
    )?;
    let sql = "INSERT INTO drive_version_v1(owner,head,id,revision,size,secret,digest,modified)
        SELECT owner,?,id,revision,size,secret,digest,modified FROM drive_v1
        WHERE owner=? AND id=? AND revision=? AND trash=0 AND secret IS NOT NULL";
    if c.execute(sql, params![new, owner, id, revision])? != 1 {
        return Err(LogError::StaleCursor);
    }
    c.execute(
        "DELETE FROM drive_grant_v1 WHERE owner=? AND id=?",
        params![owner, id],
    )?;
    c.execute(
        "UPDATE drive_sync_v1 SET local=? WHERE owner=? AND local=?",
        params![new, owner, id],
    )?;
    let update = "UPDATE drive_v1 SET id=?,size=?,secret=?,digest=?,modified=?,revision=revision+1 WHERE owner=? AND id=?";
    let now = super::super::node::now_millis() as i64;
    c.execute(
        update,
        params![new, next.size as i64, next.key, next.digest, now, owner, id],
    )?;
    Ok(())
}

impl Node {
    pub(super) fn change_version(
        &self,
        id: &str,
        revision: i64,
        source: VersionSource<'_>,
        guard: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<DrivePage, NodeError> {
        self.drive_object(id, revision)?;
        let owner = self.account_id();
        let root = self.drive_root();
        let fresh = Uuid::new_v4();
        let mut reserved = false;
        let result = (|| {
            let next = match source {
                VersionSource::Upload(path) => {
                    guard(&mut || self.reserve_drive_file(&fresh.to_string()))?;
                    reserved = true;
                    let data = objects::prepare(&root, &fresh.to_string(), path, &mut || {
                        guard(&mut || Ok(()))
                    })?;
                    Object {
                        id: fresh,
                        size: data.size,
                        key: *data.key.as_bytes(),
                        digest: data.digest,
                    }
                }
                VersionSource::Restore(old) => {
                    let uuid = Uuid::parse_str(old).map_err(|_| invalid("Invalid version"))?;
                    let record=self.drive_read(|c,owner|{
                        let sql="SELECT size,secret,digest FROM drive_version_v1 WHERE owner=? AND head=? AND id=?";
                        Ok(c.query_row(sql,params![owner,id,old],|r|Ok(Object{
                            id:uuid,size:nonnegative(r,0)?,key:r.get(1)?,digest:r.get(2)?
                        }))?)
                    })?;
                    objects::verify(&root, &record, &mut || guard(&mut || Ok(())))?;
                    record
                }
            };
            let mut published = false;
            guard(&mut || {
                self.storage.database().transaction(|c| {
                    self.storage.check_participant_account_on(c)?;
                    replace(c, &owner, id, revision, &next, !reserved)
                })?;
                published = true;
                Ok(())
            })?;
            if !published {
                return Err(NodeError::RequestConflict);
            }
            Ok(DrivePage::default())
        })();
        if reserved && result.is_err() {
            self.drive_remove_pending(&fresh.to_string())?;
        }
        result
    }
}

pub(super) enum VersionSource<'a> {
    Upload(&'a Path),
    Restore(&'a str),
}

pub(super) fn discard(
    c: &Connection,
    owner: &str,
    id: &str,
    revision: i64,
    old: &str,
) -> Result<(), LogError> {
    let sql = "DELETE FROM drive_version_v1 WHERE owner=?1 AND head=?2 AND id=?3
        AND EXISTS(SELECT 1 FROM drive_v1 WHERE owner=?1 AND id=?2 AND revision=?4 AND trash=0)";
    if c.execute(sql, params![owner, id, old, revision])? != 1 {
        return Err(LogError::StaleCursor);
    }
    c.execute(
        "INSERT INTO drive_pending_v1 VALUES(?,?,'')",
        params![owner, old],
    )?;
    Ok(())
}
