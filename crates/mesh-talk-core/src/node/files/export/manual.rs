//! A foreground Save As is the only authority to publish a manual destination.
//! Restore can finish a receipt and transfer completion, or discard unpublished staging.
use super::super::receipts::ReceiptKey;
use super::*;
use crate::node::media_store::sync_parent;

const ROW_LIMIT: i64 = 16;
// Extraction retains both the verified tar and the staged output until publication.
const STAGING_LIMIT: i64 = 2 * crate::file::directory::MAX_ARCHIVE_BYTES as i64;
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS manual_file_exports(
    token TEXT PRIMARY KEY,owner TEXT NOT NULL,account TEXT NOT NULL,device TEXT NOT NULL,
    reserved INTEGER NOT NULL,intent TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS manual_export_scope ON manual_file_exports(owner,account,device);";

type Authority<'a> =
    dyn Fn(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + 'a;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
enum Status {
    Staging,
    Prepared,
    Receipted,
    Done,
}

#[derive(Serialize, Deserialize)]
struct Manual {
    token: uuid::Uuid,
    file: ConversationId,
    destination: PathBuf,
    selected_path: PathBuf,
    replace: bool,
    parent_id: ObjectId,
    stage_id: Option<ObjectId>,
    work_id: Option<ObjectId>,
    favorite: bool,
    complete: bool,
    folder: bool,
    size: u64,
    status: Status,
    evidence: Option<Evidence>,
}
#[derive(Serialize, Deserialize)]
struct Evidence {
    object: ObjectId,
    pin: ObjectId,
    linked: bool,
    digest: [u8; 32],
    modified: std::time::SystemTime,
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
struct ObjectId(u64, [u8; 16]);

pub(super) fn open_object(path: &Path) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        opts.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let handle = opts.open(path)?;
    let meta = handle.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err(io::Error::other("export path contains a reparse point"));
        }
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err(io::Error::other("invalid export object type"));
    }
    Ok(handle)
}
fn identity(handle: &fs::File) -> io::Result<ObjectId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = handle.metadata()?;
        Ok(ObjectId(meta.dev(), u128::from(meta.ino()).to_le_bytes()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
        };
        let mut info = std::mem::MaybeUninit::<FILE_ID_INFO>::uninit();
        // SAFETY: the live handle and output buffer remain valid throughout the query.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle.as_raw_handle(),
                FileIdInfo,
                info.as_mut_ptr().cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Windows initialized FILE_ID_INFO on success.
        let info = unsafe { info.assume_init() };
        Ok(ObjectId(info.VolumeSerialNumber, info.FileId.Identifier))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = handle;
        Err(io::Error::other("file identity unavailable"))
    }
}
fn named_id(path: &Path) -> Result<ObjectId, NodeError> {
    identity(&open_object(path).map_err(io_error)?).map_err(io_error)
}

fn create_private_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

impl Manual {
    fn parent(&self) -> &Path {
        self.destination.parent().expect("validated export parent")
    }
    fn staging(&self) -> PathBuf {
        self.parent().join(format!(".mesh-save-{}", self.token))
    }
    fn work(&self) -> PathBuf {
        self.staging().join("work")
    }
    fn payload(&self) -> PathBuf {
        self.work().join("content")
    }
    fn marker(&self, root: &Path) -> PathBuf {
        root.join(format!(".mesh-receipt-{}", self.token))
    }
    fn check_parent(&self) -> Result<(), NodeError> {
        if self.destination.parent().is_none()
            || self.parent().canonicalize().map_err(io_error)? != self.parent()
            || named_id(self.parent())? != self.parent_id
        {
            return Err(NodeError::RequestConflict);
        }
        Ok(())
    }
    fn check_source(&self, node: &Node) -> Result<(), NodeError> {
        if self.favorite {
            if !node.favorite_file_available(self.file) {
                return Err(NodeError::File("favorite attachment unavailable".into()));
            }
        } else {
            node.check_attachment_export(self.file)?;
        }
        Ok(())
    }
    fn owned_staging(&self) -> Result<(), NodeError> {
        self.check_parent()?;
        let dir = self.staging();
        if self
            .stage_id
            .is_some_and(|id| named_id(&dir).ok() != Some(id))
        {
            return Err(NodeError::RequestConflict);
        }
        if !open_object(&dir)
            .map_err(io_error)?
            .metadata()
            .map_err(io_error)?
            .is_dir()
        {
            return Err(NodeError::RequestConflict);
        }
        let marker = dir.join("owner");
        let handle = open_object(&marker).map_err(io_error)?;
        if !handle.metadata().map_err(io_error)?.is_file() {
            return Err(NodeError::RequestConflict);
        }
        let mut contents = Vec::new();
        handle
            .take(17)
            .read_to_end(&mut contents)
            .map_err(io_error)?;
        if contents != self.token.as_bytes() {
            return Err(NodeError::RequestConflict);
        }
        Ok(())
    }
    fn digest(&self, path: &Path) -> Result<[u8; 32], NodeError> {
        if self.folder {
            tree_digest_excluding(path, self.size, Some(&self.marker(path)))
        } else {
            file_digest(path, self.size)
        }
    }
    fn binding(&self, path: &Path, live: Option<&fs::File>) -> Result<(), NodeError> {
        self.owned_staging()?;
        if Some(named_id(&self.work())?) != self.work_id {
            return Err(NodeError::RequestConflict);
        }
        if self.selected_path.file_name() != self.destination.file_name()
            || self
                .selected_path
                .parent()
                .ok_or(NodeError::RequestConflict)?
                .canonicalize()
                .map_err(io_error)?
                != self.parent()
        {
            return Err(NodeError::RequestConflict);
        }
        let e = self.evidence.as_ref().ok_or(NodeError::RequestConflict)?;
        if named_id(path)? != e.object {
            return Err(NodeError::RequestConflict);
        }
        let pinned_path = if self.folder {
            self.marker(path)
        } else {
            path.to_owned()
        };
        let id = named_id(&pinned_path)?;
        if id != e.pin {
            return Err(NodeError::RequestConflict);
        }
        if e.linked {
            if named_id(&self.work().join("pin"))? != id {
                return Err(NodeError::RequestConflict);
            }
        } else if let Some(handle) = live {
            if identity(handle).map_err(io_error)? != id {
                return Err(NodeError::RequestConflict);
            }
        } else if !self.folder {
            // A volume without hard links has no durable pin for a replaced file.
            return Err(NodeError::RequestConflict);
        }
        if self.folder {
            let mut marker = Vec::new();
            open_object(&pinned_path)
                .map_err(io_error)?
                .take(17)
                .read_to_end(&mut marker)
                .map_err(io_error)?;
            if marker != self.token.as_bytes() {
                return Err(NodeError::RequestConflict);
            }
        }
        Ok(())
    }
    fn verified_publication(&self, live: Option<&fs::File>) -> Result<(), NodeError> {
        match fs::symlink_metadata(self.payload()) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(NodeError::RequestConflict),
        }
        self.binding(&self.destination, live)?;
        let evidence = self.evidence.as_ref().ok_or(NodeError::RequestConflict)?;
        if !self.folder
            && let Some(handle) = live
        {
            // The verified writer and original open object survived the rename.
            let meta = handle.metadata().map_err(io_error)?;
            if meta.len() != self.size || meta.modified().map_err(io_error)? != evidence.modified {
                return Err(NodeError::RequestConflict);
            }
        } else if self.digest(&self.destination)? != evidence.digest {
            return Err(NodeError::RequestConflict);
        }
        self.binding(&self.destination, live)
    }
    fn update(&self, node: &Node, key: &ReceiptKey<'_>, receipt: bool) -> Result<(), NodeError> {
        let json = serde_json::to_string(self).map_err(|e| NodeError::File(e.to_string()))?;
        node.storage.database().transaction(|db| {
            node.storage.check_participant_account_on(db)?;
            if db.execute(
                "UPDATE manual_file_exports SET intent=?2 WHERE token=?1",
                params![self.token.to_string(), json],
            )? != 1
            {
                return Err(LogError::StaleCursor);
            }
            if receipt {
                let has_ticket = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM download_receipt_tickets
                     WHERE token=?1 AND owner=?2 AND account=?3 AND device=?4 AND file=?5)",
                    params![
                        self.token.to_string(),
                        key.owner,
                        key.account,
                        key.device,
                        key.file
                    ],
                    |row| row.get::<_, bool>(0),
                )?;
                if !has_ticket {
                    return Err(LogError::CorruptFile(
                        "missing manual export receipt ticket".into(),
                    ));
                }
                key.commit(
                    db,
                    self.selected_path
                        .to_str()
                        .ok_or(LogError::IncompatibleEventSchema)?,
                    Some(&self.token.to_string()),
                )?;
            }
            Ok(())
        })?;
        Ok(())
    }
    fn retire(&self, node: &Node) -> Result<(), NodeError> {
        node.storage.database().transaction(|db| {
            node.storage.check_participant_account_on(db)?;
            db.execute(
                "DELETE FROM manual_file_exports WHERE token=?1",
                [self.token.to_string()],
            )?;
            db.execute(
                "DELETE FROM download_receipt_tickets WHERE token=?1",
                [self.token.to_string()],
            )?;
            Ok(())
        })?;
        Ok(())
    }
    fn clean(&self, unpublished: bool) -> Result<(), NodeError> {
        self.check_parent()?;
        let stage = self.staging();
        if !stage.try_exists().map_err(io_error)? {
            return Ok(());
        }
        if self
            .stage_id
            .is_some_and(|id| named_id(&stage).ok() == Some(id))
            && fs::read_dir(&stage).map_err(io_error)?.next().is_none()
        {
            fs::remove_dir(&stage).map_err(io_error)?;
            return sync_parent(&stage).map_err(io_error);
        }
        self.owned_staging()?;
        if self.folder && !unpublished {
            let marker = self.marker(&self.destination);
            if let Some(e) = &self.evidence
                && named_id(&self.destination).ok() == Some(e.object)
                && named_id(&marker).ok() == Some(e.pin)
            {
                fs::remove_file(&marker).map_err(io_error)?;
                sync_parent(&marker).map_err(io_error)?;
            }
        }
        for entry in fs::read_dir(&stage).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            if !matches!(entry.file_name().to_str(), Some("owner" | "work")) {
                return Err(NodeError::RequestConflict);
            }
        }
        let work = self.work();
        if work.try_exists().map_err(io_error)? {
            if self.work_id.is_none() {
                fs::remove_dir(&work).map_err(io_error)?;
            } else {
                if Some(named_id(&work)?) != self.work_id {
                    return Err(NodeError::RequestConflict);
                }
                if self.status != Status::Staging {
                    for entry in fs::read_dir(&work).map_err(io_error)? {
                        let entry = entry.map_err(io_error)?;
                        let e = self.evidence.as_ref().ok_or(NodeError::RequestConflict)?;
                        match entry.file_name().to_str() {
                            Some("pin") if named_id(&entry.path())? == e.pin => (),
                            Some("content")
                                if unpublished
                                    && named_id(&entry.path())? == e.object
                                    && self.digest(&entry.path())? == e.digest => {}
                            _ => return Err(NodeError::RequestConflict),
                        }
                    }
                }
                // This exact private workspace was reserved before constructing
                // anything in it. A swapped directory fails the identity check.
                fs::remove_dir_all(&work).map_err(io_error)?;
            }
        }
        fs::remove_file(stage.join("owner")).map_err(io_error)?;
        fs::remove_dir(&stage).map_err(io_error)?;
        sync_parent(&stage).map_err(io_error)
    }
    fn finish(
        &mut self,
        node: &Node,
        key: &ReceiptKey<'_>,
        auth: &Authority<'_>,
        live: Option<&fs::File>,
    ) -> Result<(), NodeError> {
        if self.status != Status::Done {
            self.verified_publication(live)?;
            if self.status == Status::Prepared {
                auth(&mut || {
                    self.check_source(node)?;
                    self.binding(&self.destination, live)?;
                    self.status = Status::Receipted;
                    self.update(node, key, true)
                })?;
                phase("receipted");
            }
            let candidates = if self.complete {
                Some(node.completion_candidates(self.file)?)
            } else {
                None
            };
            auth(&mut || {
                self.check_source(node)?;
                self.binding(&self.destination, live)?;
                if let Some(candidates) = &candidates {
                    node.commit_file_completion(self.file, candidates)?;
                }
                self.status = Status::Done;
                self.update(node, key, false)
            })?;
        }
        auth(&mut || self.clean(false))?;
        auth(&mut || self.retire(node))
    }
}

fn phase(name: &str) {
    #[cfg(test)]
    if let Some(callback) = super::MANUAL_TEST_PHASE.get() {
        callback(name);
    }
    #[cfg(not(test))]
    let _ = name;
}

impl Node {
    /// Stage and publish exactly one foreground export. Only this call may replace
    /// an explicit destination. Restore only inspects the recorded filesystem result.
    pub fn save_manual_export_if(
        &self,
        owner: &str,
        source: ManualExportSource,
        destination: ManualExportDestination<'_>,
        mut progress: impl FnMut(FileProgress),
        authorize: impl Fn(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<PathBuf, NodeError> {
        let _gate = self.export_lock.lock().expect("export lock");
        authorize(&mut || Ok(()))?;
        let (path, to_directory) = match destination {
            ManualExportDestination::SelectedFile(path) => (path, false),
            ManualExportDestination::Directory(dir) => (dir, true),
        };
        let (file, favorite) = match source {
            ManualExportSource::Attachment(file) => (file, false),
            ManualExportSource::Favorite(file) => (file, true),
        };
        let (name, mime, size, complete, checksum) = if favorite {
            let f = self
                .favorite_file_metadata(file)
                .ok_or_else(|| NodeError::File("favorite attachment unavailable".into()))?;
            (f.name, f.mime, f.size, false, None)
        } else {
            self.check_attachment_export(file)?;
            let m = self
                .files
                .lock()
                .expect("files lock")
                .manifest(file)?
                .ok_or_else(|| NodeError::File("unknown file".into()))?;
            (
                m.name().to_owned(),
                m.mime().to_owned(),
                m.original_size(),
                !matches!(m.unprotected(), AnyManifest::V1(_))
                    && self.chunk_ids(file)?.total == u64::from(m.chunk_count()),
                Some(m.original_checksum()),
            )
        };
        let folder = to_directory && mime == crate::file::directory::MIME;
        let absolute = std::path::absolute(path).map_err(io_error)?;
        let parent = if to_directory {
            absolute.as_path()
        } else {
            absolute.parent().ok_or(NodeError::RequestConflict)?
        };
        let selected_parent = parent.to_owned();
        if folder && !parent.try_exists().map_err(io_error)? {
            authorize(&mut || fs::create_dir_all(parent).map_err(io_error))?;
        }
        let parent = parent.canonicalize().map_err(io_error)?;
        let destination = if to_directory {
            let name = if folder {
                name.strip_suffix(".tar")
                    .filter(|s| !s.is_empty())
                    .ok_or(NodeError::RequestConflict)?
            } else {
                &name
            };
            crate::util::savename::safe_save_path(&parent, name)
                .ok_or(NodeError::RequestConflict)?
        } else {
            parent.join(absolute.file_name().ok_or(NodeError::RequestConflict)?)
        };
        if destination.to_str().is_none_or(|p| p.len() > 32768) {
            return Err(NodeError::InvalidInput("invalid export destination".into()));
        }
        // Selection of an absent path confers no authority to replace a racing file.
        let replace_target = if to_directory {
            None
        } else {
            match fs::symlink_metadata(&destination) {
                Ok(meta) if meta.is_file() => Some(open_object(&destination).map_err(io_error)?),
                Ok(_) => {
                    return Err(NodeError::File(
                        "selected destination is not a regular file".into(),
                    ));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(io_error(e)),
            }
        };
        let mut op = Manual {
            token: uuid::Uuid::new_v4(),
            file,
            selected_path: selected_parent
                .join(destination.file_name().ok_or(NodeError::RequestConflict)?),
            replace: replace_target.is_some(),
            destination,
            parent_id: named_id(&parent)?,
            stage_id: None,
            work_id: None,
            favorite,
            complete,
            folder,
            size,
            status: Status::Staging,
            evidence: None,
        };
        let key = ReceiptKey::new(self, owner, file);
        let json = serde_json::to_string(&op).map_err(|e| NodeError::File(e.to_string()))?;
        let reserved = if folder { size.saturating_mul(2) } else { size };
        authorize(&mut || {
            op.check_source(self)?;
            let reserved = i64::try_from(reserved).map_err(|_| {
                NodeError::InvalidInput("export staging size exceeds capacity".into())
            })?;
            self.storage.database().transaction(|db| {
                self.storage.check_participant_account_on(db)?;
                db.execute_batch(SCHEMA)?;
                let inserted = db.execute(
                    "INSERT INTO manual_file_exports(token, owner, account, device, reserved, intent)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE (
                        SELECT count(*) < ?7 AND coalesce(sum(reserved), 0) + ?5 <= ?8
                        FROM manual_file_exports WHERE owner=?2 AND account=?3 AND device=?4)",
                    params![op.token.to_string(), owner, key.account, key.device, reserved,
                            json, ROW_LIMIT, STAGING_LIMIT],
                )?;
                if inserted == 0 {
                    return Err(LogError::AdmissionRejected(
                        "manual export recovery capacity exceeded; reconnect unavailable save destinations or inspect their .mesh-save directories".into(),
                    ));
                }
                key.reserve(db, &op.token.to_string())
            })?;
            Ok(())
        })?;
        let stage = op.staging();
        let work = op.work();
        let payload = op.payload();
        let mut published = false;
        let result = (|| {
            create_private_directory(&stage).map_err(io_error)?;
            let mut marker = fs::File::create_new(stage.join("owner")).map_err(io_error)?;
            marker
                .write_all(op.token.as_bytes())
                .and_then(|_| marker.sync_all())
                .map_err(io_error)?;
            drop(marker);
            sync_parent(&stage).map_err(io_error)?;
            create_private_directory(&work).map_err(io_error)?;
            op.stage_id = Some(named_id(&stage)?);
            op.work_id = Some(named_id(&work)?);
            sync_parent(&work).map_err(io_error)?;
            // Record which private workspace belongs to us before any writer can
            // create plaintext, including randomly named archive/tempfile intermediates.
            authorize(&mut || op.update(self, &key, false))?;
            phase("staging");
            let write = |dest: &Path| {
                if favorite {
                    self.save_favorite_file(file, dest)
                } else {
                    self.save_file_progress_inner(file, dest, &mut progress, false)
                }
            };
            if folder {
                crate::file::directory::save_retained(&work, "content.tar", size, write)?;
                let marker = op.marker(&payload);
                let mut file = fs::File::create_new(&marker).map_err(io_error)?;
                file.write_all(op.token.as_bytes())
                    .and_then(|_| file.sync_all())
                    .map_err(io_error)?;
                sync_parent(&marker).map_err(io_error)?;
            } else {
                let mut write = write;
                write(&payload)?;
            }
            let pin_source = if folder {
                op.marker(&payload)
            } else {
                payload.clone()
            };
            let pin_handle = open_object(&pin_source).map_err(io_error)?;
            // Keep a live handle even on filesystems that do not support hard links.
            let linked = match fs::hard_link(&pin_source, work.join("pin")) {
                Ok(()) => true,
                Err(_) if folder => false,
                Err(e) => {
                    return Err(NodeError::File(format!(
                        "cannot reserve a recovery hard link on this volume; choose another destination: {e}"
                    )));
                }
            };
            sync_parent(&payload).map_err(io_error)?;
            op.evidence = Some(Evidence {
                object: named_id(&payload)?,
                pin: identity(&pin_handle).map_err(io_error)?,
                linked,
                digest: match checksum {
                    Some(verified) if !folder => verified,
                    _ => op.digest(&payload)?,
                },
                modified: pin_handle
                    .metadata()
                    .and_then(|m| m.modified())
                    .map_err(io_error)?,
            });
            // Windows can refuse to rename a directory containing an open child.
            // Its on-disk marker moves with the tree and can be inspected after rename.
            let live_file = (!folder).then_some(pin_handle);
            op.status = Status::Prepared;
            authorize(&mut || op.update(self, &key, false))?;
            phase("prepared");
            authorize(&mut || {
                op.check_source(self)?;
                op.binding(&payload, live_file.as_ref())?;
                if let Some(original) = &replace_target {
                    if !op.replace
                        || named_id(&op.destination)? != identity(original).map_err(io_error)?
                    {
                        return Err(NodeError::RequestConflict);
                    }
                    fs::rename(&payload, &op.destination)
                } else {
                    publish(&payload, &op.destination)
                }
                .map_err(io_error)?;
                published = true;
                Ok(())
            })?;
            phase("renamed");
            sync_parent(&op.destination).map_err(io_error)?;
            sync_parent(&payload).map_err(io_error)?;
            op.finish(self, &key, &authorize, live_file.as_ref())?;
            Ok(op.selected_path.clone())
        })();
        if result.is_err() && !published {
            let cleanup = op.clean(true);
            if cleanup.is_ok() {
                let _ = authorize(&mut || op.retire(self));
            }
        }
        result
    }

    /// Inspect the bounded initial snapshot once. The same transaction caps all
    /// outstanding staging at 16 operations and one maximum-sized file, including directory extraction.
    pub fn recover_manual_exports_if(
        &self,
        owner: &str,
        authorize: impl Fn(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let _gate = self.export_lock.lock().expect("export lock");
        authorize(&mut || Ok(()))?;
        let db = self.storage.database();
        let account = self.account_id();
        let device = self.user_id();
        let ops = db.read(|c| {
            let exists = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='manual_file_exports')",
                [],
                |row| row.get::<_, bool>(0),
            )?;
            if !exists {
                return Ok(Vec::new());
            }
            let mut statement = c.prepare(
                "SELECT token,intent FROM manual_file_exports
                 WHERE owner=?1 AND account=?2 AND device=?3 ORDER BY rowid LIMIT ?4",
            )?;
            let rows = statement.query_map(params![owner, account, device, ROW_LIMIT], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        for (token, json) in ops {
            let mut op: Manual = serde_json::from_str(&json)
                .map_err(|e| NodeError::File(format!("invalid manual export journal: {e}")))?;
            if op.token.to_string() != token
                || !op.destination.is_absolute()
                || op.destination.parent().is_none()
            {
                return Err(NodeError::RequestConflict);
            }
            authorize(&mut || Ok(()))?;
            let key = ReceiptKey::new(self, owner, op.file);
            if op.status == Status::Staging
                || (op.status == Status::Prepared && fs::symlink_metadata(op.payload()).is_ok())
            {
                if op.status == Status::Prepared {
                    let payload = op.payload();
                    if op.binding(&payload, None).is_err()
                        || op.digest(&payload).ok() != op.evidence.as_ref().map(|e| e.digest)
                    {
                        continue;
                    }
                }
                if op.clean(true).is_ok() || (op.status == Status::Staging && op.work_id.is_none())
                {
                    authorize(&mut || op.retire(self))?;
                }
                continue;
            }
            match op.finish(self, &key, &authorize, None) {
                Ok(()) => (),
                Err(NodeError::RequestConflict | NodeError::File(_)) => {
                    let accessible = match fs::symlink_metadata(&op.destination) {
                        Ok(_) => true,
                        Err(e) => e.kind() == io::ErrorKind::NotFound,
                    };
                    let revoked = if op.favorite {
                        !self.favorite_file_available(op.file)
                    } else {
                        self.file_is_protected(op.file)? || self.hidden_received_file(op.file)?
                    };
                    let retained = if op.favorite {
                        !revoked
                    } else {
                        self.file_ready_to_save(op.file)?
                    };
                    // A receipt already committed historically. If the output subsequently
                    // changed, keep surviving transfer chunks and drop only our evidence.
                    if accessible
                        && (retained || revoked || op.status == Status::Receipted)
                        && op.clean(true).is_ok()
                    {
                        authorize(&mut || op.retire(self))?;
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

#[test]
fn unlinked_export_requires_the_exact_live_object_even_for_identical_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().canonicalize().unwrap();
    let destination = parent.join("saved");
    let mut export = Manual {
        token: uuid::Uuid::new_v4(),
        file: ConversationId::new([1; 32]),
        selected_path: destination.clone(),
        destination,
        replace: false,
        parent_id: named_id(&parent).unwrap(),
        stage_id: None,
        work_id: None,
        favorite: false,
        complete: false,
        folder: false,
        size: 1,
        status: Status::Prepared,
        evidence: None,
    };
    fs::create_dir_all(export.work()).unwrap();
    fs::write(export.staging().join("owner"), export.token.as_bytes()).unwrap();
    export.stage_id = Some(named_id(&export.staging()).unwrap());
    export.work_id = Some(named_id(&export.work()).unwrap());
    let path = export.payload();
    fs::write(&path, b"x").unwrap();
    let original = open_object(&path).unwrap();
    let id = named_id(&path).unwrap();
    export.evidence = Some(Evidence {
        object: id,
        pin: id,
        linked: false,
        digest: export.digest(&path).unwrap(),
        modified: original.metadata().unwrap().modified().unwrap(),
    });
    export.binding(&path, Some(&original)).unwrap();
    let other = parent.join("other");
    fs::write(&other, b"x").unwrap();
    let different = open_object(&other).unwrap();
    for handle in [None, Some(&different)] {
        assert!(matches!(
            export.binding(&path, handle),
            Err(NodeError::RequestConflict)
        ));
    }
}
