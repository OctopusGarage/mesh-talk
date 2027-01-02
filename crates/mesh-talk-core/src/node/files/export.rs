//! Installation-local automatic export intents. The verified receipt precedes
//! completion/reclamation so a lost IPC reply can replay the same publication.
mod manual;
use super::*;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::PathBuf};

#[derive(Serialize, Deserialize)]
struct Intent {
    destination: PathBuf,
    staging: PathBuf,
    marker: uuid::Uuid,
    folder: bool,
    size: u64,
    checksum: [u8; 32],
    object: Option<(u64, u64)>,
    phase: Phase,
    #[serde(default)]
    ordered_receipt: bool,
}
#[derive(Serialize, Deserialize)]
enum Phase {
    Planned,
    Prepared([u8; 32]),
    Published([u8; 32]),
    Complete([u8; 32]),
}

fn io_error(e: io::Error) -> NodeError {
    NodeError::File(format!("attachment export: {e}"))
}

pub(super) fn has_export_table(c: &rusqlite::Connection) -> Result<bool, LogError> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='automatic_file_exports')",
        [],
        |row| row.get(0),
    )?)
}
impl Node {
    pub(super) fn check_attachment_export(&self, file: ConversationId) -> Result<(), NodeError> {
        self.check_export_permission(file, false)
    }

    fn check_export_permission(
        &self,
        file: ConversationId,
        automatic: bool,
    ) -> Result<(), NodeError> {
        self.reject_protected_file(file)?;
        if self.hidden_received_file(file)? {
            return Err(NodeError::File("file expired".into()));
        }
        // A manual export can be the sender's own copy. A fresh automatic
        // publication always requires positive incoming consent, even on retry.
        let allowed = match self.attachment_consent_status(file)? {
            Some(ReceiveDecision::Accepted) => true,
            Some(ReceiveDecision::Pending | ReceiveDecision::Declined) => false,
            None => !automatic,
        };
        if !allowed {
            return Err(NodeError::Authorization("download requires consent".into()));
        }
        Ok(())
    }
    /// The profile lease excludes other processes. This gate serializes renderer
    /// retries without holding a database lock during filesystem operations.
    #[cfg(test)]
    pub(super) fn save_automatic_download(
        &self,
        owner: &str,
        file: ConversationId,
        directory: &Path,
    ) -> Result<PathBuf, NodeError> {
        self.save_automatic_download_if(owner, file, directory, |commit| commit())
    }
    pub fn save_automatic_download_if(
        &self,
        owner: &str,
        file: ConversationId,
        directory: &Path,
        authorize: impl Fn(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<PathBuf, NodeError> {
        let _guard = self.export_lock.lock().expect("export mutex poisoned");
        authorize(&mut || Ok(()))?;
        let key = (
            owner,
            self.account_id(),
            self.user_id(),
            hex::encode(file.as_bytes()),
        );
        let db = self.storage.database();
        if !db.read(has_export_table)? {
            db.transaction(|c| {
                c.execute_batch(
                    "CREATE TABLE IF NOT EXISTS automatic_file_exports(
                        owner TEXT NOT NULL, account TEXT NOT NULL, device TEXT NOT NULL, file TEXT NOT NULL,
                        intent TEXT NOT NULL, completed INTEGER NOT NULL, acknowledged INTEGER NOT NULL DEFAULT 0,
                        UNIQUE(owner,account,device,file));
                     CREATE INDEX IF NOT EXISTS automatic_file_export_capacity
                        ON automatic_file_exports(owner,account,device,acknowledged)",
                )?;
                Ok(())
            })?;
        }
        let prior: Option<String> = db.read(|c| {
            Ok(c.query_row(
                "SELECT intent FROM automatic_file_exports WHERE owner=?1 AND account=?2 AND device=?3 AND file=?4",
                params![key.0, key.1, key.2, key.3],
                |row| row.get(0),
            ).optional()?)
        })?;
        let write_record = |intent: &Intent| -> Result<(), NodeError> {
            let mut representation =
                serde_json::to_value(intent).map_err(|e| NodeError::File(e.to_string()))?;
            if matches!(intent.phase, Phase::Complete(_)) {
                representation["ordered_receipt"] = true.into();
            }
            let json = representation.to_string();
            db.transaction(|c| {
                self.storage.check_participant_account_on(c)?;
                let receipt = receipts::ReceiptKey::new(self, owner, file);
                if matches!(intent.phase, Phase::Planned) {
                    receipt.reserve(c, &intent.marker.to_string())?;
                } else if matches!(intent.phase, Phase::Complete(_)) {
                    let path = intent.destination.to_str().ok_or(LogError::IncompatibleEventSchema)?;
                    if intent.ordered_receipt {
                        receipt.commit(c,path,Some(&intent.marker.to_string()))?;
                    } else {
                        receipt.import_automatic(c,path)?;
                    }
                }
                c.execute(
                    "INSERT INTO automatic_file_exports(owner,account,device,file,intent,completed) VALUES(?1,?2,?3,?4,?5,?6)
                    ON CONFLICT(owner,account,device,file) DO UPDATE SET intent=excluded.intent,completed=excluded.completed",
                    params![key.0, key.1, key.2, key.3, json, matches!(intent.phase, Phase::Complete(_))],
                )?;
                Ok(())
            })?;
            Ok(())
        };
        let record = |intent: &Intent| authorize(&mut || write_record(intent));
        let prior = prior
            .map(|json| serde_json::from_str::<Intent>(&json))
            .transpose()
            .map_err(|e| NodeError::File(format!("invalid export journal: {e}")))?;
        if let Some(intent) = &prior
            && let Phase::Complete(digest) = intent.phase
        {
            intent.verify(&intent.destination, digest)?;
            if !intent.ordered_receipt {
                record(intent)?;
            } else {
                authorize(&mut || Ok(()))?;
            }
            return Ok(intent.destination.clone());
        }
        // Already published objects can restore a receipt by identity and
        // digest alone. A prepared payload still on disk must pass the gate
        // at rename, even if the renderer calls it resumable.
        if prior
            .as_ref()
            .is_none_or(|intent| matches!(intent.phase, Phase::Planned))
        {
            self.check_export_permission(file, true)?;
        }
        let manifest = self
            .files
            .lock()
            .expect("files mutex")
            .manifest(file)?
            .ok_or_else(|| NodeError::File("unknown file".into()))?;
        let folder = manifest.mime() == crate::file::directory::MIME;
        let mut intent = match prior {
            Some(intent) => intent,
            None => {
                let full = db.read(|c| {
                    Ok(c.query_row(
                        "SELECT count(*) >= 4096 FROM automatic_file_exports
                         WHERE owner=?1 AND account=?2 AND device=?3 AND acknowledged=0",
                        params![key.0, key.1, key.2],
                        |row| row.get::<_, bool>(0),
                    )?)
                })?;
                if full {
                    return Err(NodeError::File(
                        "automatic export journal capacity exceeded".into(),
                    ));
                }
                let directory = directory.canonicalize().map_err(io_error)?;
                let name = if folder {
                    manifest
                        .name()
                        .strip_suffix(".tar")
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| NodeError::File("invalid directory archive name".into()))?
                } else {
                    manifest.name()
                };
                let dest = crate::util::savename::safe_save_path(&directory, name)
                    .ok_or_else(|| NodeError::File("invalid export name".into()))?;
                let mut builder = tempfile::Builder::new();
                builder.prefix(".mesh-export-");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    builder.permissions(fs::Permissions::from_mode(0o700));
                }
                let staging = builder.tempdir_in(&directory).map_err(io_error)?;
                let marker = uuid::Uuid::new_v4();
                let mut token =
                    fs::File::create_new(staging.path().join("owner")).map_err(io_error)?;
                token
                    .write_all(marker.as_bytes())
                    .and_then(|_| token.sync_all())
                    .map_err(io_error)?;
                super::super::media_store::sync_parent(&staging.path().join("owner"))
                    .map_err(io_error)?;
                super::super::media_store::sync_parent(staging.path()).map_err(io_error)?;
                let intent = Intent {
                    destination: dest,
                    staging: staging.path().to_owned(),
                    marker,
                    folder,
                    size: manifest.original_size(),
                    checksum: manifest.original_checksum(),
                    object: None,
                    phase: Phase::Planned,
                    ordered_receipt: true,
                };
                record(&intent)?;
                let _ = staging.keep();
                #[cfg(test)]
                interrupt("planned")?;
                intent
            }
        };
        if intent.size != manifest.original_size()
            || intent.checksum != manifest.original_checksum()
        {
            return Err(NodeError::RequestConflict);
        }
        let payload = intent.staging.join("content");
        let building = intent.staging.join("building");
        let resumed = !matches!(intent.phase, Phase::Planned);
        let published_before_retry = matches!(intent.phase, Phase::Published(_));
        if !matches!(intent.phase, Phase::Published(_)) {
            intent.check_staging()?;
        }
        if matches!(intent.phase, Phase::Planned) {
            if building.try_exists().map_err(io_error)? {
                fs::remove_dir_all(&building).map_err(io_error)?;
            }
            // A crash after moving the verified payload but before Prepared
            // leaves it inside our private staging area.
            match fs::symlink_metadata(&payload) {
                Ok(meta) if meta.is_dir() => fs::remove_dir_all(&payload).map_err(io_error)?,
                Ok(_) => fs::remove_file(&payload).map_err(io_error)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(io_error(e)),
            }
            fs::create_dir(&building).map_err(io_error)?;
            let built = building.join("content");
            let digest = if folder {
                let built = crate::file::directory::save_retained(
                    &building,
                    "content.tar",
                    intent.size,
                    |archive| self.save_directory_archive(file, archive),
                )?;
                tree_digest(&built, intent.size)?
            } else {
                self.save_directory_archive(file, &built)?;
                intent.checksum
            };
            fs::rename(built, &payload).map_err(io_error)?;
            fs::remove_dir(&building).map_err(io_error)?;
            super::super::media_store::sync_parent(&payload).map_err(io_error)?;
            super::super::media_store::sync_parent(&intent.staging).map_err(io_error)?;
            intent.object = Some(object_id(&payload).map_err(io_error)?);
            intent.phase = Phase::Prepared(digest);
            record(&intent)?;
            #[cfg(test)]
            interrupt("prepared")?;
        }
        if let Phase::Prepared(digest) = intent.phase {
            match fs::symlink_metadata(&payload) {
                Ok(_) => {
                    if resumed {
                        intent.verify(&payload, digest)?;
                    }
                    authorize(&mut || {
                        self.check_export_permission(file, true)?;
                        publish(&payload, &intent.destination).map_err(io_error)
                    })?;
                    #[cfg(test)]
                    interrupt("renamed")?;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    intent.verify(&intent.destination, digest)?;
                }
                Err(e) => return Err(io_error(e)),
            }
            super::super::media_store::sync_parent(&intent.destination).map_err(io_error)?;
            super::super::media_store::sync_parent(&payload).map_err(io_error)?;
            intent.phase = Phase::Published(digest);
            record(&intent)?;
            #[cfg(test)]
            interrupt("published")?;
        }
        let Phase::Published(digest) = intent.phase else {
            unreachable!("publication recorded")
        };
        if published_before_retry {
            intent.verify(&intent.destination, digest)?;
        }
        if intent.staging.try_exists().map_err(io_error)? {
            let marker = intent.staging.join("owner");
            if marker.try_exists().map_err(io_error)? {
                intent.check_staging()?;
                fs::remove_file(marker).map_err(io_error)?;
            }
            fs::remove_dir(&intent.staging).map_err(io_error)?;
        }
        if !matches!(manifest.unprotected(), AnyManifest::V1(_)) {
            let candidates = self.completion_candidates(file)?;
            authorize(&mut || self.commit_file_completion(file, &candidates).map(|_| ()))?;
        }
        #[cfg(test)]
        interrupt("reclaimed")?;
        intent.phase = Phase::Complete(digest);
        record(&intent)?;
        Ok(intent.destination)
    }
}

impl Intent {
    fn check_staging(&self) -> Result<(), NodeError> {
        if !fs::symlink_metadata(&self.staging)
            .map_err(io_error)?
            .is_dir()
        {
            return Err(NodeError::RequestConflict);
        }
        let owner = self.staging.join("owner");
        let metadata = fs::symlink_metadata(&owner).map_err(io_error)?;
        if !metadata.is_file() || metadata.len() != 16 {
            return Err(NodeError::RequestConflict);
        }
        let mut token = [0; 16];
        fs::File::open(owner)
            .and_then(|mut file| file.read_exact(&mut token))
            .map_err(io_error)?;
        if &token != self.marker.as_bytes() {
            return Err(NodeError::RequestConflict);
        }
        for entry in fs::read_dir(&self.staging).map_err(io_error)? {
            let name = entry.map_err(io_error)?.file_name();
            if !matches!(name.to_str(), Some("owner" | "building" | "content")) {
                return Err(NodeError::RequestConflict);
            }
        }
        Ok(())
    }
    fn verify(&self, path: &Path, digest: [u8; 32]) -> Result<(), NodeError> {
        if Some(object_id(path).map_err(io_error)?) != self.object {
            return Err(NodeError::RequestConflict);
        }
        let actual = if self.folder {
            tree_digest(path, self.size)?
        } else {
            file_digest(path, self.size)?
        };
        if actual != digest {
            return Err(NodeError::RequestConflict);
        }
        Ok(())
    }
}

#[cfg(unix)]
fn object_id(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}
#[cfg(windows)]
fn object_id(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        GetFileInformationByHandle,
    };
    let handle = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: the open handle remains live and the API initializes the result on success.
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: GetFileInformationByHandle succeeded.
    let info = unsafe { info.assume_init() };
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}
#[cfg(not(any(windows, unix)))]
fn object_id(_path: &Path) -> io::Result<(u64, u64)> {
    Err(io::Error::other("file identity unavailable"))
}

fn file_digest(path: &Path, size: u64) -> Result<[u8; 32], NodeError> {
    let meta = fs::symlink_metadata(path).map_err(io_error)?;
    if !meta.is_file() || meta.len() != size {
        return Err(NodeError::RequestConflict);
    }
    let mut hash = Sha256::new();
    let count = io::copy(
        &mut manual::open_object(path).map_err(io_error)?.take(size + 1),
        &mut hash,
    )
    .map_err(io_error)?;
    if count != size {
        return Err(NodeError::RequestConflict);
    }
    Ok(hash.finalize().into())
}

fn tree_digest(root: &Path, budget: u64) -> Result<[u8; 32], NodeError> {
    tree_digest_excluding(root, budget, None)
}

fn tree_digest_excluding(
    root: &Path,
    budget: u64,
    ignore: Option<&Path>,
) -> Result<[u8; 32], NodeError> {
    if !fs::symlink_metadata(root).map_err(io_error)?.is_dir() {
        return Err(NodeError::RequestConflict);
    }
    let mut rows = std::collections::BTreeMap::new();
    let mut dirs = vec![root.to_path_buf()];
    let mut remaining = budget;
    while let Some(dir) = dirs.pop() {
        let directory = manual::open_object(&dir).map_err(io_error)?;
        if !directory.metadata().map_err(io_error)?.is_dir() {
            return Err(NodeError::RequestConflict);
        }
        for entry in fs::read_dir(dir).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let path = entry.path();
            if Some(path.as_path()) == ignore {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .expect("descendant")
                .to_str()
                .ok_or(NodeError::RequestConflict)?;
            if rows.len() >= 10000 || rel.len() > 1024 {
                return Err(NodeError::RequestConflict);
            }
            let meta = fs::symlink_metadata(&path).map_err(io_error)?;
            let digest = if meta.is_dir() {
                dirs.push(path.clone());
                None
            } else if meta.is_file() && meta.len() <= remaining {
                remaining -= meta.len();
                Some(file_digest(&path, meta.len())?)
            } else {
                return Err(NodeError::RequestConflict);
            };
            rows.insert(rel.to_owned(), digest);
        }
    }
    let mut hash = Sha256::new();
    for (name, digest) in rows {
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name);
        hash.update([u8::from(digest.is_some())]);
        if let Some(digest) = digest {
            hash.update(digest);
        }
    }
    Ok(hash.finalize().into())
}

#[cfg(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "ios",
    target_os = "android"
))]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both C strings remain alive until the rename syscall returns.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
#[cfg(windows)]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    // SAFETY: both arguments are NUL-terminated buffers valid throughout the call.
    let result = unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileExW(
            wide(from).as_ptr(),
            wide(to).as_ptr(),
            windows_sys::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
#[cfg(not(any(
    windows,
    target_os = "macos",
    target_os = "linux",
    target_os = "ios",
    target_os = "android"
)))]
fn publish(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::other("exclusive rename unavailable"))
}

impl Node {
    /// A saved path committed by the desktop projection permits retiring older
    /// replay receipts. Unacknowledged work stays reserved until recovery.
    pub fn acknowledge_download_paths(
        &self,
        owner: &str,
        paths: &std::collections::BTreeMap<String, String>,
    ) -> Result<(), NodeError> {
        if paths.is_empty() {
            return Ok(());
        }
        let account = self.account_id();
        let device = self.user_id();
        let database = self.storage.database();
        let pending = database.read(|c| {
            if !has_export_table(c)? {
                return Ok(false);
            }
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM automatic_file_exports
                 WHERE owner=?1 AND account=?2 AND device=?3 AND acknowledged=0 AND completed=1)",
                params![owner, account, device],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        if !pending {
            return Ok(());
        }
        database.transaction(|c| {
            self.storage.check_participant_account_on(c)?;
            let mut statement = c.prepare_cached(
                "UPDATE automatic_file_exports SET acknowledged=1
                 WHERE owner=?1 AND account=?2 AND device=?3 AND file=?4
                 AND completed=1 AND acknowledged=0 AND json_extract(intent,'$.destination')=?5",
            )?;
            for (id, path) in paths {
                statement.execute(params![owner, account, device, id, path])?;
            }
            c.execute(
                "DELETE FROM automatic_file_exports WHERE rowid IN
                (SELECT rowid FROM automatic_file_exports
                 WHERE owner=?1 AND account=?2 AND device=?3 AND acknowledged=1
                 ORDER BY rowid DESC LIMIT -1 OFFSET 500)",
                params![owner, account, device],
            )?;
            Ok(())
        })?;
        Ok(())
    }
    /// Restore journal entries only for this renderer's bounded pending queue.
    /// Completed exports can already have reclaimed their input chunks.
    pub fn journaled_downloads(
        &self,
        owner: &str,
        files: &[String],
    ) -> Result<Vec<String>, NodeError> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self.storage.database().read(|c| {
            if !has_export_table(c)? {
                return Ok(Vec::new());
            }
            let mut statement = c.prepare_cached(
                "SELECT 1 FROM automatic_file_exports
                 WHERE owner=?1 AND account=?2 AND device=?3 AND file=?4",
            )?;
            let account = self.account_id();
            let device = self.user_id();
            let mut result = Vec::new();
            for file in files {
                if statement.exists(params![owner, account, device, file])? {
                    result.push(file.clone());
                }
            }
            Ok(result)
        })?)
    }
}

#[cfg(test)]
thread_local!(pub(super) static INTERRUPT: std::cell::Cell<Option<&'static str>>=const { std::cell::Cell::new(None) });
#[cfg(test)]
fn interrupt(point: &str) -> Result<(), NodeError> {
    if INTERRUPT.get() == Some(point) {
        INTERRUPT.set(None);
        return Err(NodeError::File("interrupted export".into()));
    }
    Ok(())
}

#[cfg(test)]
thread_local!(pub(super) static MANUAL_TEST_PHASE: std::cell::Cell<Option<fn(&str)>> = const { std::cell::Cell::new(None) });
