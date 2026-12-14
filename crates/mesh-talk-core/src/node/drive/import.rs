//! Import a bounded selection atomically. Directory members are copied once.
//! Neither a local path nor a chat reference remains as a live share.
use super::super::FavoriteSource;
use super::*;

struct Item {
    id: String,
    action: DriveAction,
    path: Option<PathBuf>,
    payload: Option<objects::Prepared>,
}
fn collect(
    path: &Path,
    parent: &str,
    depth: usize,
    items: &mut Vec<Item>,
) -> Result<(), NodeError> {
    if depth >= 32 || items.len() >= 256 {
        return Err(invalid("Import at most 256 items and 32 levels at once"));
    }
    let meta = path.symlink_metadata().map_err(io)?;
    if !(meta.is_file() || meta.is_dir()) {
        return Err(invalid("Symbolic links and special files are excluded"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("Reparse points are excluded"));
        }
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| invalid("Invalid file name"))?;
    name_ok(name)?;
    let id = Uuid::new_v4().to_string();
    items.push(Item {
        id: id.clone(),
        action: DriveAction::Folder {
            parent: parent.to_owned(),
            name: name.to_owned(),
        },
        path: meta.is_file().then(|| path.to_owned()),
        payload: None,
    });
    if meta.is_dir() {
        for entry in std::fs::read_dir(path).map_err(io)? {
            collect(&entry.map_err(io)?.path(), &id, depth + 1, items)?;
        }
    }
    Ok(())
}

impl Node {
    fn drive_attachment(
        &self,
        source: &FavoriteSource,
    ) -> Result<super::super::favorites::FavoriteFile, NodeError> {
        if source.message_ids.len() != 1 {
            return Err(invalid("Select one attachment"));
        }
        let message = self
            .capture_favorite(source.clone(), Default::default())?
            .messages
            .pop()
            .ok_or_else(|| invalid("Missing message"))?;
        let file = message
            .file
            .filter(|file| {
                file.mime != crate::file::directory::MIME && message.expires_at_ms.is_none()
            })
            .ok_or_else(|| invalid("Expected a non-expiring file"))?;
        name_ok(&file.name)?;
        Ok(file)
    }
    pub(super) fn drive_import(
        &self,
        parent: String,
        path: &Path,
        source: Option<&FavoriteSource>,
        sync: Option<(&str, &str)>,
        guard: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<DrivePage, NodeError> {
        let owner = self.account_id();
        let root = self.drive_root();
        self.drive_read(|c, o| check_parent(c, o, parent.clone(), ""))?;
        let mut items = Vec::new();
        let staging;
        let original;
        if let Some(reference) = source {
            let file = self.drive_attachment(reference)?;
            let conv = super::super::favorites::conversation(&file.file_conv)
                .ok_or_else(|| invalid("Invalid attachment"))?;
            staging = tempfile::tempdir().map_err(io)?;
            let target = staging.path().join(&file.name);
            self.stage_drive_attachment(conv, &target)?;
            collect(&target, &parent, 0, &mut items)?;
            original = Some(file);
        } else {
            collect(path, &parent, 0, &mut items)?;
            original = None;
        }
        if sync.is_some() && (items.len() != 1 || items[0].path.is_none()) {
            return Err(invalid("Sync expects a regular file"));
        }
        let mut reservations = Vec::new();
        let result = (|| {
            for item in &mut items {
                if let Some(path) = &item.path {
                    guard(&mut || self.reserve_drive_file(&item.id))?;
                    reservations.push(item.id.clone());
                    item.payload = Some(objects::prepare(&root, &item.id, path, &mut || {
                        guard(&mut || Ok(()))
                    })?);
                }
            }
            let mut published = false;
            guard(&mut || {
                if let Some(reference) = source
                    && self.drive_attachment(reference)?.file_conv
                        != original
                            .as_ref()
                            .ok_or_else(|| invalid("Missing source"))?
                            .file_conv
                {
                    return Err(NodeError::RequestConflict);
                }
                if let Some((device, _)) = sync {
                    self.require_drive_sibling(device)?;
                }
                self.storage.database().transaction(|c| {
                    self.storage.check_participant_account_on(c)?;
                    for item in &items {
                        catalog::apply(c, &owner, &item.action, &item.id, item.payload.as_ref())?;
                    }
                    if let Some((device, remote)) = sync {
                        let sql =
                            "INSERT INTO drive_sync_v1(owner,device,source,local) VALUES(?,?,?,?)";
                        c.execute(sql, params![owner, device, remote, items[0].id])?;
                    }
                    Ok(())
                })?;
                published = true;
                Ok(())
            })?;
            if !published {
                return Err(NodeError::RequestConflict);
            }
            Ok(DrivePage::default())
        })();
        if result.is_err() {
            for id in reservations {
                self.drive_remove_pending(&id)?;
            }
        }
        result
    }
}

// The certificate is verified at both ends. A discovered matching account ID
// alone cannot opt in a device or receive the linked-device feed.
impl Node {
    fn require_drive_sibling(&self, device: &str) -> Result<(), NodeError> {
        let peer = self
            .routing_peer(device)
            .ok_or_else(|| invalid("Linked device unavailable"))?;
        if peer.post_office
            || peer.public == self.identity.public()
            || peer.account_id != Some(self.account_id())
            || !self.certified_sibling(&peer.public)
        {
            return Err(invalid("Certified linked device required"));
        }
        Ok(())
    }
    pub fn drive_sync_received(&self, device: &str, id: &str) -> Result<bool, NodeError> {
        self.require_drive_sibling(device)?;
        Uuid::parse_str(id).map_err(|_| invalid("Invalid sync item"))?;
        self.drive_read(|c,owner|{
            let sql="SELECT EXISTS(SELECT 1 FROM drive_sync_v1 WHERE owner=? AND device=? AND source=?)";
            Ok(c.query_row(sql,params![owner,device,id],|r|r.get(0))?)
        })
    }
    pub fn drive_sync_import(
        &self,
        device: &str,
        id: &str,
        path: &Path,
        mut guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<DrivePage, NodeError> {
        if self.drive_sync_received(device, id)? {
            return Ok(DrivePage::default());
        }
        self.drive_import(String::new(), path, None, Some((device, id)), &mut guard)
    }
}
