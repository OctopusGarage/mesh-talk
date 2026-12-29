//! SQL operations never call filesystem or network code. New ciphertext is
//! durable before publication. A failed or interrupted import leaves a pending
//! row for bounded recovery on the next drive operation.
use super::*;
use std::sync::LazyLock;

/// Exact integer across SQLite, Rust and the desktop JSON bridge.
pub(super) const UNTIL_REVOKED: i64 = 9_007_199_254_740_991;

static PROCESS: LazyLock<String> = LazyLock::new(|| Uuid::new_v4().to_string());

impl Node {
    pub(super) fn drive_cleanup(&self) -> Result<(), NodeError> {
        let ids = self.drive_read(|c, owner| {
            let mut stmt =
                c.prepare("SELECT id FROM drive_pending_v1 WHERE owner=? AND process<>? LIMIT 32")?;
            let rows = stmt.query_map(params![owner, *PROCESS], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        for id in ids {
            self.drive_remove_pending(&id)?;
        }
        Ok(())
    }
    pub(super) fn drive_remove_pending(&self, id: &str) -> Result<(), NodeError> {
        let uuid = Uuid::parse_str(id).map_err(|_| invalid("Invalid pending file"))?;
        let pending = self.drive_read(|c, owner| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM drive_pending_v1 WHERE owner=? AND id=?)
                AND NOT EXISTS(SELECT 1 FROM drive_v1 WHERE owner=? AND id=?)
                AND NOT EXISTS(SELECT 1 FROM drive_archive_v1 WHERE owner=?1 AND id=?2)
                AND NOT EXISTS(SELECT 1 FROM drive_version_v1 WHERE owner=?1 AND id=?2)",
                params![owner, id, owner, id],
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        if pending {
            match std::fs::remove_file(self.drive_root().join(format!("{uuid}.partial"))) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io(e)),
            }
            match std::fs::remove_file(self.drive_root().join(uuid.to_string())) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io(e)),
            }
            self.storage.database().transaction(|c| {
                self.storage.check_participant_account_on(c)?;
                c.execute(
                    "DELETE FROM drive_pending_v1 WHERE owner=? AND id=?",
                    params![self.account_id(), id],
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }
    pub(super) fn reserve_drive_file(&self, id: &str) -> Result<(), NodeError> {
        self.storage.database().transaction(|c| {
            self.storage.check_participant_account_on(c)?;
            reserve(c, &self.account_id(), id)
        })?;
        Ok(())
    }
}
pub(super) fn list(
    c: &Connection,
    owner: &str,
    parent: String,
    query: &str,
    offset: u32,
    trash: bool,
    shared_only: bool,
) -> Result<DrivePage, LogError> {
    let trail = check_parent(c, owner, parent.clone(), "")?;
    let bytes = c.query_row(
        "SELECT (SELECT coalesce(sum(size),0) FROM drive_v1 WHERE owner=?1) +
        (SELECT coalesce(sum(size),0) FROM drive_version_v1 WHERE owner=?1)",
        [owner],
        |r| nonnegative(r, 0),
    )?;
    let mut stmt=c.prepare("SELECT id,parent,name,size,secret IS NULL,revision,modified,
        EXISTS(SELECT 1 FROM drive_grant_v1 g WHERE g.owner=drive_v1.owner AND g.id=drive_v1.id AND g.expires>? AND g.account NOT GLOB 'used:*') AS has_grant,
        (SELECT count(*) FROM drive_replica_v1 x WHERE x.owner=drive_v1.owner AND x.id=drive_v1.id)
        FROM drive_v1 WHERE owner=? AND trash=? AND (parent=? OR ? OR ?!='' OR ?7) AND (NOT ?7 OR has_grant)
        AND instr(lower(name),lower(?))>0 ORDER BY name,id LIMIT 101 OFFSET ?")?;
    let args = params![
        super::super::node::now_millis() as i64,
        owner,
        trash,
        parent,
        trash,
        query,
        shared_only,
        query,
        offset
    ];
    let rows = stmt.query_map(args, |r| {
        Ok(DriveEntry {
            publication: None,
            sha256: None,
            access_mask: 0,
            id: r.get(0)?,
            parent: r.get(1)?,
            name: r.get(2)?,
            size: nonnegative(r, 3)?,
            folder: r.get(4)?,
            revision: r.get(5)?,
            modified: r.get(6)?,
            shared: r.get(7)?,
            replicas: r.get(8)?,
        })
    })?;
    let mut entries = rows.collect::<Result<Vec<_>, _>>()?;
    let more = crate::node::catalog::take_page(&mut entries, 100);
    // Resolve distinct parent names for this local page only (at most 100).
    let mut folders = std::collections::BTreeMap::new();
    if trash || shared_only || !query.is_empty() {
        let mut folder = c.prepare(
            "SELECT name FROM drive_v1 WHERE owner=? AND id=? AND secret IS NULL AND trash=0",
        )?;
        for entry in &entries {
            if !entry.parent.is_empty()
                && !folders.contains_key(&entry.parent)
                && let Some(name) = folder
                    .query_row(params![owner, entry.parent], |r| r.get::<_, String>(0))
                    .optional()?
            {
                folders.insert(entry.parent.clone(), name);
            }
        }
    }
    Ok(DrivePage {
        trail,
        folders,
        entries,
        more,
        bytes,
        protection: protection::status(c, owner)?,
        stores: stores::list(c, owner)?.stores,
        ..Default::default()
    })
}

// Only the local owner may inspect recipients or the storage locations.
// A null expiry denotes a storage receipt, which confers no reading rights.
pub(super) fn access(
    c: &Connection,
    owner: &str,
    id: &str,
    revision: i64,
    offset: u32,
) -> Result<DrivePage, LogError> {
    let active = "SELECT EXISTS(SELECT 1 FROM drive_v1 WHERE owner=? AND id=? AND revision=? AND secret IS NOT NULL)";
    if !c.query_row(active, params![owner, id, revision], |r| {
        r.get::<_, bool>(0)
    })? {
        return Err(LogError::StaleCursor);
    }
    let mut stmt = c.prepare(
        "SELECT account,expires FROM (
        SELECT account,expires FROM drive_grant_v1 WHERE owner=?1 AND id=?2 AND expires>?3
        UNION ALL SELECT office,NULL FROM drive_replica_v1 WHERE owner=?1 AND id=?2)
        ORDER BY account IN ('public:lan','public:reachable') DESC,
                 (expires IS NOT NULL AND account NOT GLOB 'used:*') DESC, account,expires LIMIT 51 OFFSET ?4",
    )?;
    let args = params![owner, id, super::super::node::now_millis() as i64, offset];
    let mut access = stmt
        .query_map(args, |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let more = crate::node::catalog::take_page(&mut access, 50);
    Ok(DrivePage {
        access,
        more,
        ..Default::default()
    })
}

pub(super) fn apply(
    c: &Connection,
    owner: &str,
    action: &DriveAction,
    new_id: &str,
    payload: Option<&objects::Prepared>,
) -> Result<(), LogError> {
    use DriveAction::*;
    let now = super::super::node::now_millis() as i64;
    match action {
        Protect {
            id,
            revision,
            enabled,
        } => protection::configure(c, owner, id, *revision, *enabled)?,
        AddStore { pin } => stores::register(c, owner, pin)?,
        RemoveStore { device } => stores::remove(c, owner, device)?,
        DeleteVersion { id, revision, old } => versions::discard(c, owner, id, *revision, old)?,
        Grant {
            id,
            revision,
            account,
            expires,
        } => {
            let public = matches!(account.as_str(), "public:lan" | "public:reachable");
            if !(public
                || matches!(account.len(), 32 | 64)
                    && account.bytes().all(|b| b.is_ascii_hexdigit()))
                || *expires <= now
                || (*expires != UNTIL_REVOKED && *expires > now + 365 * 86400000)
            {
                return Err(reject("Invalid grant"));
            }
            if public {
                c.execute("DELETE FROM drive_grant_v1 WHERE owner=? AND id=? AND account IN ('public:lan','public:reachable')", params![owner,id])?;
            }
            grant(c, owner, id, *revision, account, *expires)?;
        }
        RemoveGrant {
            id,
            revision,
            account,
            expires,
        } => {
            let delete =
                "DELETE FROM drive_grant_v1 WHERE owner=? AND id=? AND account=? AND expires=?";
            if c.execute(delete, params![owner, id, account, expires])? != 1 {
                return Err(LogError::StaleCursor);
            }
            let update = "UPDATE drive_v1 SET revision=revision+1 WHERE owner=? AND id=? AND revision=? AND trash=0";
            if c.execute(update, params![owner, id, revision])? != 1 {
                return Err(LogError::StaleCursor);
            }
        }
        ForgetReplica {
            id,
            revision,
            office,
        } => {
            let sql="DELETE FROM drive_replica_v1 WHERE owner=?1 AND id=?2 AND office=?3
                AND EXISTS(SELECT 1 FROM drive_v1 WHERE owner=?1 AND id=?2 AND revision=?4 AND trash=1)";
            if c.execute(sql, params![owner, id, office, revision])? != 1 {
                return Err(LogError::StaleCursor);
            }
        }
        Revoke { id, revision } => {
            let sql =
                "UPDATE drive_v1 SET revision=revision+1 WHERE owner=? AND id=? AND revision=?";
            if c.execute(sql, params![owner, id, revision])? != 1 {
                return Err(LogError::StaleCursor);
            }
            c.execute(
                "DELETE FROM drive_grant_v1 WHERE owner=? AND id=?",
                params![owner, id],
            )?;
        }
        Folder { parent, name } => {
            name_ok(name)?;
            check_parent(c, owner, parent.clone(), new_id)?;
            if c.query_row(
                "SELECT count(*) FROM drive_v1 WHERE owner=?",
                [owner],
                |r| r.get::<_, i64>(0),
            )? >= 16384
            {
                return Err(reject("Drive entry limit reached"));
            }
            let sql = "INSERT INTO drive_v1(owner,id,parent,name,size,secret,digest,modified) VALUES(?,?,?,?,?,?,?,?)";
            let args = params![
                owner,
                new_id,
                parent,
                name,
                payload.map_or(0, |p| p.size as i64),
                payload.map(|p| p.key.as_bytes()),
                payload.map(|p| p.digest),
                now
            ];
            c.execute(sql, args)?;
            if payload.is_some() {
                finish_reservation(c, owner, new_id)?;
            }
        }
        Rename { id, revision, .. }
        | Move { id, revision, .. }
        | Trash { id, revision }
        | Restore { id, revision }
        | Purge { id, revision } => {
            let trashed = matches!(action, Restore { .. } | Purge { .. });
            let sql = "SELECT parent,name,secret IS NULL FROM drive_v1 WHERE owner=? AND id=? AND revision=? AND trash=?";
            let (mut parent, mut name, folder): (String, String, bool) = c
                .query_row(sql, params![owner, id, revision, trashed], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()?
                .ok_or(LogError::StaleCursor)?;
            if matches!(action, Trash { .. } | Purge { .. }) {
                c.execute(
                    "DELETE FROM drive_policy_v1 WHERE owner=? AND id=?",
                    params![owner, id],
                )?;
                let children = "SELECT EXISTS(SELECT 1 FROM drive_v1 WHERE owner=? AND parent=?)";
                if folder && c.query_row(children, params![owner, id], |r| r.get::<_, bool>(0))? {
                    return Err(reject("Empty this folder and its trashed items first"));
                }
                c.execute(
                    "DELETE FROM drive_grant_v1 WHERE owner=? AND id=?",
                    params![owner, id],
                )?;
            }
            if matches!(action, Purge { .. }) {
                if c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM drive_replica_v1 WHERE owner=? AND id=?)",
                    params![owner, id],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(reject(
                        "Restore the file and release its office copies before purging",
                    ));
                }
                if !folder {
                    c.execute(
                        "DELETE FROM drive_sync_v1 WHERE owner=? AND local=?",
                        params![owner, id],
                    )?;
                    let queue = "INSERT INTO drive_pending_v1 SELECT owner,id,'' FROM drive_version_v1 WHERE owner=? AND head=?";
                    c.execute(queue, params![owner, id])?;
                    c.execute(
                        "DELETE FROM drive_version_v1 WHERE owner=? AND head=?",
                        params![owner, id],
                    )?;
                    c.execute(
                        "INSERT INTO drive_pending_v1 VALUES(?,?,'')",
                        params![owner, id],
                    )?;
                }
                c.execute(
                    "DELETE FROM drive_v1 WHERE owner=? AND id=?",
                    params![owner, id],
                )?;
                return Ok(());
            }
            if let Rename { name: n, .. } = action {
                name_ok(n)?;
                name.clone_from(n)
            }
            if let Move { parent: p, .. } = action {
                parent.clone_from(p)
            }
            check_parent(c, owner, parent.clone(), id)?;
            let sql = "UPDATE drive_v1 SET name=?,parent=?,trash=?,modified=?,revision=revision+1 WHERE owner=? AND id=?";
            c.execute(
                sql,
                params![name, parent, matches!(action, Trash { .. }), now, owner, id],
            )?;
        }
        _ => return Err(reject("Unexpected drive operation")),
    }
    Ok(())
}

pub(super) fn finish_reservation(c: &Connection, owner: &str, id: &str) -> Result<(), LogError> {
    let delete = "DELETE FROM drive_pending_v1 WHERE owner=? AND id=? AND process=?";
    if c.execute(delete, params![owner, id, *PROCESS])? != 1 {
        return Err(LogError::StaleCursor);
    }
    Ok(())
}

pub(super) fn reserve(c: &Connection, owner: &str, id: &str) -> Result<(), LogError> {
    c.execute(
        "INSERT INTO drive_pending_v1 VALUES(?,?,?)",
        params![owner, id, *PROCESS],
    )?;
    Ok(())
}

pub(super) fn grant(
    c: &Connection,
    owner: &str,
    id: &str,
    revision: i64,
    account: &str,
    expires: i64,
) -> Result<(), LogError> {
    let now = super::super::node::now_millis() as i64;
    if expires <= now {
        return Err(reject("Expired grant"));
    }
    c.execute(
        "DELETE FROM drive_grant_v1 WHERE owner=? AND expires<=?",
        params![owner, now],
    )?;
    let counts="SELECT count(*),count(DISTINCT CASE WHEN length(account)=64 AND account<>? THEN account END)
                FROM drive_grant_v1 WHERE owner=? AND NOT (id=? AND account=?)";
    let (total, groups): (i64, i64) =
        c.query_row(counts, params![account, owner, id, account], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    if total >= 4096 || (account.len() == 64 && groups >= 128) {
        return Err(reject("Drive grant limit reached"));
    }
    let sql = "INSERT OR REPLACE INTO drive_grant_v1 SELECT owner,id,?,? FROM drive_v1
                WHERE owner=? AND id=? AND revision=? AND trash=0 AND secret IS NOT NULL";
    if c.execute(sql, params![account, expires, owner, id, revision])? != 1 {
        return Err(LogError::StaleCursor);
    }
    Ok(())
}
