//! Device-local personal files, independent of chat retention.
mod archive;
mod archive_sync;
mod catalog;
mod import;
mod links;
mod objects;
mod portable;
mod protection;
mod replica;
pub use replica::ReplicaAction;
mod share;
mod stores;
mod versions;
mod withdrawal;
pub(crate) use share::{PREFIX, Request};
// Never a legacy "ready" or eight-byte resume offset. Only before Retain data.
pub(crate) const RETAIN_BUSY: &[u8] = b"MTDR1-busy";
#[cfg(test)]
mod tests;
use super::{Node, NodeError};
use crate::eventlog::LogError;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum DriveAction {
    Protect {
        id: String,
        revision: i64,
        enabled: bool,
    },
    Stores,
    AddStore {
        pin: String,
    },
    RemoveStore {
        device: String,
    },
    CreateLink {
        id: String,
        revision: i64,
        expires: i64,
        once: bool,
        recipient: Option<String>,
    },
    GenerateKey,
    Backup {
        path: PathBuf,
        key: String,
    },
    Recover {
        path: PathBuf,
        key: String,
    },
    Versions {
        id: String,
        revision: i64,
    },
    Replace {
        id: String,
        revision: i64,
        path: PathBuf,
    },
    RestoreVersion {
        id: String,
        revision: i64,
        old: String,
    },
    DeleteVersion {
        id: String,
        revision: i64,
        old: String,
    },
    SharedList {
        offset: u32,
    },
    ArchiveList {
        group: String,
        offset: u32,
    },
    ArchiveImport {
        group: String,
        path: PathBuf,
    },
    ArchiveWithdraw {
        group: String,
        id: String,
    },
    ArchiveRemove {
        group: String,
        id: String,
    },
    ArchiveExport {
        group: String,
        id: String,
        path: PathBuf,
    },
    List {
        parent: String,
        query: String,
        offset: u32,
        trash: bool,
    },
    Access {
        id: String,
        revision: i64,
        offset: u32,
    },
    RemoveGrant {
        id: String,
        revision: i64,
        account: String,
        expires: i64,
    },
    ForgetReplica {
        id: String,
        revision: i64,
        office: String,
    },
    Grant {
        id: String,
        revision: i64,
        account: String,
        expires: i64,
    },
    Revoke {
        id: String,
        revision: i64,
    },
    Folder {
        parent: String,
        name: String,
    },
    Attachment {
        source: super::FavoriteSource,
    },
    Import {
        parent: String,
        path: PathBuf,
    },
    Export {
        id: String,
        revision: i64,
        path: PathBuf,
    },
    Rename {
        id: String,
        revision: i64,
        name: String,
    },
    Move {
        id: String,
        revision: i64,
        parent: String,
    },
    Trash {
        id: String,
        revision: i64,
    },
    Restore {
        id: String,
        revision: i64,
    },
    Purge {
        id: String,
        revision: i64,
    },
}
#[derive(Deserialize, Clone)]
pub struct DriveSource {
    pub source: String,
    pub device: String,
    pub id: String,
    pub revision: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DriveEntry {
    pub id: String,
    pub name: String,
    pub parent: String,
    pub size: u64,
    pub folder: bool,
    pub revision: i64,
    pub modified: i64,
    pub shared: bool,
    #[serde(default)]
    pub replicas: u32,
    /// Optional on pre-aggregation peers. Present on readable remote files and local archive rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default)]
    pub access_mask: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<String>,
}
#[derive(Default, Serialize)]
pub struct DrivePage {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sharing_disabled: bool,
    /// Local catalog only. Never included in remote entry advertisements.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trail: Vec<(String, String)>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub folders: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_key: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub protection: Vec<(String, u32)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stores: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub archive_hosts: Vec<withdrawal::ArchiveHost>,
    /// Full history totals (confirmed, outstanding) before the detail limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive_receipts: Option<(u32, u32)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub archive_links: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub archive_waiting: Vec<String>,
    pub entries: Vec<DriveEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub access: Vec<(String, Option<i64>)>,
    pub more: bool,
    pub bytes: u64,
}
struct Object {
    id: Uuid,
    size: u64,
    key: [u8; 32],
    digest: [u8; 32],
}
fn nonnegative(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value: i64 = row.get(index)?;
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
}
fn invalid(message: &str) -> NodeError {
    NodeError::InvalidInput(message.into())
}
fn io(error: std::io::Error) -> NodeError {
    NodeError::Log(error.into())
}
fn reject(reason: &str) -> LogError {
    LogError::AdmissionRejected(reason.into())
}
impl DriveEntry {
    pub fn validate_name(name: &str) -> Result<(), NodeError> {
        Ok(name_ok(name)?)
    }
}
pub(crate) fn name_ok(name: &str) -> Result<(), LogError> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
    }) {
        return Err(reject("Reserved file name"));
    }
    if name.trim().is_empty()
        || name.len() > 255
        || name.trim() != name
        || name.ends_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return Err(reject("Invalid file or folder name"));
    }
    Ok(())
}
fn check_parent(
    c: &Connection,
    owner: &str,
    mut parent: String,
    id: &str,
) -> Result<Vec<(String, String)>, LogError> {
    let mut trail = Vec::new();
    for _ in 0..64 {
        if parent.is_empty() {
            trail.reverse();
            return Ok(trail);
        }
        if parent == id {
            return Err(reject("Cannot move into a descendant"));
        }
        let (next, name): (String, String) = c
            .query_row(
                "SELECT parent,name FROM drive_v1 WHERE owner=? AND id=? AND secret IS NULL AND trash=0",
                params![owner, parent],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| reject("Folder unavailable"))?;
        trail.push((parent, name));
        parent = next;
    }
    Err(reject("Folder nesting limit reached"))
}
fn setup(c: &Connection) -> Result<(), LogError> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS drive_v1(
        owner TEXT NOT NULL,id TEXT NOT NULL,parent TEXT NOT NULL,name TEXT NOT NULL,
        size INTEGER NOT NULL,secret BLOB,digest BLOB,modified INTEGER NOT NULL,
        revision INTEGER NOT NULL DEFAULT 1,trash INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(owner,id));
        CREATE TABLE IF NOT EXISTS drive_policy_v1(
            owner TEXT NOT NULL,id TEXT NOT NULL,device TEXT NOT NULL,PRIMARY KEY(owner,id,device));
        CREATE TABLE IF NOT EXISTS drive_store_v1(
            owner TEXT NOT NULL,device TEXT NOT NULL,pin TEXT NOT NULL,PRIMARY KEY(owner,device));
        CREATE TABLE IF NOT EXISTS drive_sync_v1(
            owner TEXT NOT NULL,device TEXT NOT NULL,source TEXT NOT NULL,local TEXT NOT NULL,
            PRIMARY KEY(owner,device,source),UNIQUE(owner,local));
        CREATE TABLE IF NOT EXISTS drive_version_v1(
            owner TEXT NOT NULL,head TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,
            size INTEGER NOT NULL,secret BLOB NOT NULL,digest BLOB NOT NULL,modified INTEGER NOT NULL,
            PRIMARY KEY(owner,id),UNIQUE(owner,head,revision));
        CREATE TABLE IF NOT EXISTS drive_archive_v1(
            owner TEXT NOT NULL,id TEXT NOT NULL,space TEXT NOT NULL,name TEXT NOT NULL,
            size INTEGER NOT NULL,secret BLOB NOT NULL,digest BLOB NOT NULL,modified INTEGER NOT NULL,
            PRIMARY KEY(owner,id),UNIQUE(owner,space,name COLLATE NOCASE));
        CREATE TABLE IF NOT EXISTS drive_origin_v1(
            owner TEXT NOT NULL,id TEXT NOT NULL,source TEXT NOT NULL,device TEXT NOT NULL,
            remote TEXT NOT NULL,registered INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(owner,id));
        CREATE INDEX IF NOT EXISTS drive_origin_source ON drive_origin_v1(owner,source,device,remote);
        CREATE VIEW IF NOT EXISTS drive_served_archive_v1 AS
            SELECT a.* FROM drive_archive_v1 a WHERE NOT EXISTS(
                SELECT 1 FROM drive_origin_v1 o WHERE o.owner=a.owner AND o.id=a.id AND o.registered=0);
        CREATE TABLE IF NOT EXISTS drive_follower_v1(
            owner TEXT NOT NULL,id TEXT NOT NULL,account TEXT NOT NULL,device TEXT NOT NULL,
            confirmed INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(owner,id,account,device));
        CREATE TABLE IF NOT EXISTS drive_withdrawn_v1(
            owner TEXT NOT NULL,id TEXT NOT NULL,space TEXT NOT NULL,digest BLOB NOT NULL,
            withdrawn INTEGER NOT NULL,PRIMARY KEY(owner,id));
        CREATE TABLE IF NOT EXISTS drive_chain_v2(
            owner TEXT NOT NULL,id TEXT NOT NULL,source TEXT NOT NULL,device TEXT NOT NULL,
            remote TEXT NOT NULL,verified INTEGER NOT NULL,PRIMARY KEY(owner,id));
        CREATE INDEX IF NOT EXISTS drive_chain_root ON drive_chain_v2(owner,device,remote);
        CREATE TABLE IF NOT EXISTS drive_via_v2(
            owner TEXT NOT NULL,id TEXT NOT NULL,device TEXT NOT NULL,via TEXT NOT NULL,
            PRIMARY KEY(owner,id,device));
        CREATE TABLE IF NOT EXISTS drive_replica_v1(owner TEXT NOT NULL,id TEXT NOT NULL,office TEXT NOT NULL,PRIMARY KEY(owner,id,office));
        CREATE TABLE IF NOT EXISTS drive_pending_v1(owner TEXT NOT NULL,id TEXT NOT NULL,process TEXT NOT NULL,PRIMARY KEY(owner,id));
        CREATE TABLE IF NOT EXISTS drive_grant_v1(owner TEXT NOT NULL,id TEXT NOT NULL,account TEXT NOT NULL,expires INTEGER NOT NULL,PRIMARY KEY(owner,id,account));
        CREATE UNIQUE INDEX IF NOT EXISTS drive_names_v1 ON drive_v1(owner,parent,name COLLATE NOCASE) WHERE trash=0;
        CREATE INDEX IF NOT EXISTS drive_children_v1 ON drive_v1(owner,trash,parent,name,id);")?;
    Ok(())
}
impl Node {
    fn drive_root(&self) -> PathBuf {
        self.storage.root().join("drive-v1").join(self.account_id())
    }
    fn drive_read<T>(
        &self,
        read: impl FnOnce(&Connection, &str) -> Result<T, LogError>,
    ) -> Result<T, NodeError> {
        let owner = self.account_id();
        let db = self.storage.database();
        if !db.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='drive_chain_v2')",
                [],
                |r| r.get::<_, bool>(0),
            )?)
        })? {
            db.transaction(|c| {
                self.storage.check_participant_account_on(c)?;
                setup(c)
            })?;
        }
        Ok(db.read(|c| {
            self.storage.check_participant_account_on(c)?;
            read(c, &owner)
        })?)
    }
    fn drive_object(&self, id: &str, revision: i64) -> Result<Object, NodeError> {
        let uuid = Uuid::parse_str(id).map_err(|_| invalid("Invalid file identifier"))?;
        self.drive_read(|c, owner| {
            let sql = "SELECT size,secret,digest FROM drive_v1
                WHERE owner=? AND id=? AND revision=? AND trash=0 AND secret IS NOT NULL";
            Ok(c.query_row(sql, params![owner, id, revision], |r| {
                Ok(Object {
                    id: uuid,
                    size: nonnegative(r, 0)?,
                    key: r.get(1)?,
                    digest: r.get(2)?,
                })
            })?)
        })
    }
    pub fn drive_copy_to(
        &self,
        id: String,
        revision: i64,
        dir: &Path,
        guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<PathBuf, NodeError> {
        let name: String = self.drive_read(|c, owner| {
            Ok(c.query_row(
                "SELECT name FROM drive_v1 WHERE owner=? AND id=? AND revision=? AND trash=0",
                params![owner, id, revision],
                |r| r.get(0),
            )?)
        })?;
        name_ok(&name)?;
        let path = dir.join(name);
        self.drive(
            DriveAction::Export {
                id,
                revision,
                path: path.clone(),
            },
            guard,
        )?;
        Ok(path)
    }
    pub fn drive(
        &self,
        action: DriveAction,
        mut guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<DrivePage, NodeError> {
        use DriveAction::*;
        match &action {
            Stores => return self.drive_read(stores::list),
            CreateLink { .. } => return self.make_link(&action, &mut guard),
            GenerateKey => {
                return Ok(DrivePage {
                    recovery_key: Some(crate::recovery::key::RecoveryKey::generate().display()),
                    ..Default::default()
                });
            }
            Backup { path, key } => return self.drive_backup(path, key, &mut guard),
            Recover { path, key } => return self.drive_recover(path, key, &mut guard),
            Versions { id, revision } => {
                return self.drive_read(|c, owner| versions::list(c, owner, id, *revision));
            }
            Replace { id, revision, path } => {
                return self.change_version(
                    id,
                    *revision,
                    versions::VersionSource::Upload(path),
                    &mut guard,
                );
            }
            RestoreVersion { id, revision, old } => {
                return self.change_version(
                    id,
                    *revision,
                    versions::VersionSource::Restore(old),
                    &mut guard,
                );
            }
            SharedList { offset } => {
                return self.drive_read(|c, owner| {
                    catalog::list(c, owner, String::new(), "", *offset, false, true)
                });
            }
            ArchiveList { group, offset } => {
                return self.archive_list(group, *offset);
            }
            ArchiveImport { group, path } => {
                return self.archive_import(group, path, None, &mut guard);
            }
            ArchiveRemove { group, id } | ArchiveWithdraw { group, id } => {
                let withdraw = matches!(action, ArchiveWithdraw { .. });
                guard(&mut || self.archive_remove(group, id, withdraw))?;
                self.drive_remove_pending(id)?;
                return Ok(DrivePage::default());
            }
            _ => {}
        }
        if let List {
            parent,
            query,
            offset,
            trash,
        } = action
        {
            if query.len() > 255 {
                return Err(invalid("Search too long"));
            }
            self.drive_cleanup()?;
            return self.drive_read(|c, owner| {
                catalog::list(c, owner, parent, &query, offset, trash, false)
            });
        }
        if let Access {
            id,
            revision,
            offset,
        } = action
        {
            return self.drive_read(|c, owner| catalog::access(c, owner, &id, revision, offset));
        }
        let root = self.drive_root();
        if let Export { ref path, .. } | ArchiveExport { ref path, .. } = action {
            let resolve = || match &action {
                Export { id, revision, .. } => self.drive_object(id, *revision),
                ArchiveExport { group, id, .. } => self.archive_object(id, group),
                _ => unreachable!(),
            };
            let object = resolve()?;
            let staged = objects::export(&root, &object, path, &mut || guard(&mut || Ok(())))?;
            let mut staged = Some(staged);
            guard(&mut || {
                resolve()?;
                staged
                    .take()
                    .ok_or(NodeError::RequestConflict)?
                    .persist_noclobber(path)
                    .map_err(|e| io(e.error))?;
                super::media_store::sync_parent(path).map_err(io)
            })?;
            return Ok(DrivePage::default());
        }
        self.drive_read(|_, _| Ok(()))?;
        let owner = self.account_id();
        let new_id = Uuid::new_v4().to_string();
        if let Import { parent, path } = action {
            return self.drive_import(parent, &path, None, None, &mut guard);
        }
        if let Attachment { source } = action {
            return self.drive_import(
                String::new(),
                Path::new(""),
                Some(&source),
                None,
                &mut guard,
            );
        }
        if let Grant { account, .. } = &action
            && account.len() == 64
        {
            let channel =
                super::favorites::conversation(account).ok_or_else(|| invalid("Invalid group"))?;
            if self.channel_owner_account_id(channel).is_none()
                || !self.channel_can_send(channel)?
            {
                return Err(invalid("Current account group required"));
            }
        }
        let mut published = false;
        let result = guard(&mut || {
            self.storage.database().transaction(|c| {
                self.storage.check_participant_account_on(c)?;
                catalog::apply(c, &owner, &action, &new_id, None)
            })?;
            published = true;
            Ok(())
        });
        result?;
        if !published {
            return Err(NodeError::RequestConflict);
        }
        match action {
            Purge { id, .. } => {
                self.drive_remove_pending(&id)?;
                self.drive_cleanup()?;
            }
            DeleteVersion { old, .. } => self.drive_remove_pending(&old)?,
            _ => {}
        }
        Ok(DrivePage::default())
    }
}
