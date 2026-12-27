//! One foreground export or restore. Android owns the short-lived URI grant.
//! No provider callback runs while a profile lease or a Rust mutex is held.
use crate::{
    MobileError, MobileSession, Result,
    login::LocalLogin,
    new_runtime,
    profiles::{LocalProfiles, PhoneStore},
};
use mesh_talk_app::{
    recovery::{sync_directory, sync_tree},
    storage_password,
};
use mesh_talk_core::{
    identity::user::User,
    node::Node,
    recovery::{BackupPreview, key::RecoveryKey},
};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const CHUNK: usize = 256 * 1024;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const WORK: &str = ".mobile-archive-work";

fn invalid<T>(_: T) -> MobileError {
    MobileError::Unavailable
}

#[derive(uniffi::Record)]
pub struct ArchiveSummary {
    pub account_id: String,
    pub created_ms: u64,
    pub bytes: u64,
    pub messages: u64,
    pub groups: u64,
    pub favorites: u64,
    pub missing_media: u64,
    pub missing_favorites: u64,
    pub migration: bool,
}

impl ArchiveSummary {
    fn new(preview: BackupPreview, bytes: u64) -> Self {
        Self {
            account_id: preview.account_id,
            created_ms: preview.created_at_ms,
            bytes,
            messages: preview.messages,
            groups: preview.channels,
            favorites: preview.favorites,
            missing_media: preview.missing_media,
            missing_favorites: preview.missing_favorite_files,
            migration: preview.migration,
        }
    }
}

// This exact directory is reserved for Core's temporary plaintext and
// unpublished profiles. Only the installation lease may create or remove it.
pub(super) fn clear_work(root: &Path) -> Result<()> {
    let dir = root.join(WORK);
    match fs::symlink_metadata(&dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(dir).map_err(invalid),
        _ => Err(MobileError::Profile),
    }
}

pub(super) fn discard_interrupted_work(root: &Path) {
    // A live inspector or restorer holds this non-blocking lease until its
    // scratch directory has been retired. Never impede ordinary sign-in.
    if root.join(WORK).exists()
        && let Ok(_lease) = PhoneStore::acquire(root)
    {
        let _ = clear_work(root);
    }
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(root: &Path) -> Result<Self> {
        clear_work(root)?;
        let path = root.join(WORK);
        fs::create_dir(&path).map_err(invalid)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

enum Phase {
    Empty,
    Input,
    Verified { key: RecoveryKey, account: String },
    Installing,
    Output,
}

struct Transfer {
    file: File,
    bytes: u64,
    phase: Phase,
}

#[derive(uniffi::Object)]
pub struct MobileArchive {
    root: PathBuf,
    finished: AtomicBool,
    transfer: Mutex<Transfer>,
}

struct Stream<'a> {
    transfer: &'a mut Transfer,
    finished: &'a AtomicBool,
}

impl Stream<'_> {
    fn check(&self) -> io::Result<()> {
        if self.finished.load(Ordering::Acquire) {
            return Err(io::Error::other("archive closed"));
        }
        Ok(())
    }
}

impl Write for Stream<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.check()?;
        if bytes.len() as u64 > MAX_BYTES.saturating_sub(self.transfer.bytes) {
            return Err(io::Error::other("archive too large"));
        }
        let count = self.transfer.file.write(bytes)?;
        self.transfer.bytes += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.transfer.file.flush()
    }
}

impl Read for Stream<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        self.transfer.file.read(bytes)
    }
}

impl MobileArchive {
    fn active(&self) -> Result<()> {
        if self.finished.load(Ordering::Acquire) {
            return Err(MobileError::Locked);
        }
        Ok(())
    }

    fn stream(&self, action: impl FnOnce(&mut Stream<'_>) -> Result<()>) -> Result<()> {
        let mut transfer = self.transfer.try_lock().map_err(|_| MobileError::Busy)?;
        self.active()?;
        action(&mut Stream {
            transfer: &mut transfer,
            finished: &self.finished,
        })
    }

    fn inspect_file(&self, state: &mut Transfer, key: &RecoveryKey) -> Result<ArchiveSummary> {
        let scratch = Scratch::new(&self.root)?;
        state.file.rewind().map_err(invalid)?;
        let preview = Node::inspect_encrypted_recovery_archive(
            Stream {
                transfer: state,
                finished: &self.finished,
            },
            key,
            &scratch.0,
        )
        .map_err(invalid)?;
        state.file.rewind().map_err(invalid)?;
        self.active()?;
        Ok(ArchiveSummary::new(preview, state.bytes))
    }
}

#[uniffi::export]
pub fn new_archive_key() -> String {
    RecoveryKey::generate().display()
}

fn parse_key(input: String) -> Result<RecoveryKey> {
    let input = Zeroizing::new(input);
    if input.len() > 256 {
        return Err(MobileError::InvalidInput);
    }
    RecoveryKey::parse(&input).map_err(|_| MobileError::InvalidInput)
}

#[uniffi::export]
impl MobileArchive {
    #[uniffi::constructor]
    pub fn begin(root: String) -> Result<Arc<Self>> {
        if root.is_empty() {
            return Err(MobileError::InvalidInput);
        }
        let root = PathBuf::from(root);
        fs::create_dir_all(&root).map_err(invalid)?;
        let file = tempfile::tempfile_in(&root).map_err(invalid)?;
        Ok(Arc::new(Self {
            root,
            finished: AtomicBool::new(false),
            transfer: Mutex::new(Transfer {
                file,
                bytes: 0,
                phase: Phase::Empty,
            }),
        }))
    }

    pub fn cancel(&self) {
        self.finished.store(true, Ordering::Release);
    }

    pub fn prepare(
        &self,
        login: Option<String>,
        password: String,
        proof: Option<String>,
        recovery_key: String,
        migration: bool,
    ) -> Result<ArchiveSummary> {
        let key = parse_key(recovery_key)?;
        let mut state = self.transfer.try_lock().map_err(|_| MobileError::Busy)?;
        self.active()?;
        if !matches!(state.phase, Phase::Empty) {
            return Err(MobileError::Conflict);
        }
        // Use a new, private offline sign-in so neither the current device
        // unlock nor a previously authenticated session can authorize export.
        let root = self
            .root
            .to_str()
            .ok_or(MobileError::InvalidInput)?
            .to_owned();
        let owner = match login {
            Some(alias) => MobileSession::sign_in(root, alias, password, proof)?,
            None => MobileSession::open(root, password, None)?,
        };
        let result = owner.access(|s, _| {
            self.active()?;
            let clock = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(invalid)?;
            s.node
                .write_portable_archive(
                    Stream {
                        transfer: &mut state,
                        finished: &self.finished,
                    },
                    &key,
                    clock.as_millis() as u64,
                    migration,
                )
                .map_err(invalid)?;
            let summary = self.inspect_file(&mut state, &key)?;
            if summary.account_id != s.node.account_id() || summary.migration != migration {
                return Err(MobileError::Conflict);
            }
            Ok(summary)
        });
        let closed = owner.lock();
        if result.is_err() || closed.is_err() {
            self.cancel();
        }
        closed?;
        let summary = result?;
        self.active()?;
        state.phase = Phase::Output;
        Ok(summary)
    }

    pub fn rewind(&self) -> Result<()> {
        self.stream(|stream| {
            if !matches!(stream.transfer.phase, Phase::Output) {
                return Err(MobileError::Conflict);
            }
            stream.transfer.file.rewind().map_err(invalid)?;
            Ok(())
        })
    }

    pub fn read_chunk(&self) -> Result<Vec<u8>> {
        let mut chunk = vec![0; CHUNK];
        self.stream(|stream| {
            if !matches!(stream.transfer.phase, Phase::Output) {
                return Err(MobileError::Conflict);
            }
            let count = stream.read(&mut chunk).map_err(invalid)?;
            chunk.truncate(count);
            Ok(())
        })?;
        Ok(chunk)
    }

    pub fn write_chunk(&self, bytes: Vec<u8>) -> Result<()> {
        if bytes.is_empty() || bytes.len() > CHUNK {
            return Err(MobileError::InvalidInput);
        }
        self.stream(|stream| {
            if !matches!(stream.transfer.phase, Phase::Empty | Phase::Input) {
                return Err(MobileError::Conflict);
            }
            stream.transfer.phase = Phase::Input;
            if stream.write_all(&bytes).is_err() {
                self.cancel();
                return Err(MobileError::Unavailable);
            }
            Ok(())
        })
    }

    pub fn inspect(&self, recovery_key: String) -> Result<ArchiveSummary> {
        let key = parse_key(recovery_key)?;
        let mut state = self.transfer.try_lock().map_err(|_| MobileError::Busy)?;
        self.active()?;
        if !matches!(state.phase, Phase::Input) {
            return Err(MobileError::Conflict);
        }
        let _lease = PhoneStore::acquire(&self.root)?;
        let preview = self.inspect_file(&mut state, &key)?;
        state.phase = Phase::Verified {
            key,
            account: preview.account_id.clone(),
        };
        Ok(preview)
    }

    pub fn restore(&self, alias: String, password: String) -> Result<String> {
        let password = Zeroizing::new(password);
        if !User::validate_username(&alias)
            || password.len() < 8
            || password.len() > 1024
            || password.trim() != password.as_str()
        {
            return Err(MobileError::InvalidInput);
        }
        let mut state = self.transfer.try_lock().map_err(|_| MobileError::Busy)?;
        self.active()?;
        let Phase::Verified { account, .. } = &state.phase else {
            return Err(MobileError::Conflict);
        };
        let store = PhoneStore::acquire(&self.root)?;
        // A password-only profile cannot yet prove its account ID to
        // another local user. Name it first to make collision checks exact.
        if LocalProfiles::inspect(&self.root)?.legacy {
            return Err(MobileError::AccountExists);
        }
        store.available(None, Some(&alias), Some(account))?;
        let expected = account.clone();
        let Phase::Verified { key: secret, .. } =
            std::mem::replace(&mut state.phase, Phase::Installing)
        else {
            return Err(MobileError::Conflict);
        };
        let scratch = Scratch::new(&self.root)?;
        let profile = scratch.0.join("profile");
        let storage = Zeroizing::new(storage_password());
        let runtime = new_runtime()?;
        let _enter = runtime.enter();
        state.file.rewind().map_err(invalid)?;
        let (installed, preview) = Node::install_encrypted_recovery_archive(
            Stream {
                transfer: &mut state,
                finished: &self.finished,
            },
            &secret,
            &scratch.0,
            &profile,
            &storage,
        )
        .map_err(invalid)?;
        self.active()?;
        if preview.account_id != expected || installed.account_id() != expected {
            return Err(MobileError::Conflict);
        }
        let name = match installed.account_display_name(&expected).map_err(invalid)? {
            Some(name) => name,
            None => {
                // Older desktop snapshots may predate signed profile names.
                // A phone must be able to reopen this account offline.
                installed
                    .set_profile_display_name(&alias)
                    .map_err(invalid)?;
                alias.clone()
            }
        };
        LocalLogin::install(
            &profile,
            &installed,
            &storage,
            &alias,
            &password,
            &name,
            || self.active(),
        )?;
        let device = installed.user_id();
        installed.close_profile().map_err(invalid)?;
        self.active()?;
        let (_, unlocked) = LocalLogin::authenticate(&profile.join("login"), &alias, &password)?;
        let reopened = Node::open_recovery_profile(&profile, &unlocked).map_err(invalid)?;
        if reopened.account_id() != expected || reopened.user_id() != device {
            return Err(MobileError::Conflict);
        }
        reopened.close_profile().map_err(invalid)?;
        let destination = store.destination(&profile)?;
        sync_tree(&profile).map_err(invalid)?;
        if self.finished.swap(true, Ordering::AcqRel) {
            return Err(MobileError::Locked);
        }
        fs::rename(&profile, &destination).map_err(invalid)?;
        sync_directory(destination.parent().ok_or(MobileError::Profile)?).map_err(invalid)?;
        Ok(device)
    }
}
