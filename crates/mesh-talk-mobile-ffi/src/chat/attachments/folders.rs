//! One closed, provider-independent tree under the existing private staging
//! lease. Android supplies individual names and file bytes, never a path.
use super::*;
use std::collections::BTreeSet;

const MAX_ENTRIES: u32 = 512;
const MAX_DEPTH: usize = 16;
const MAX_RELATIVE_BYTES: usize = 512;

pub(super) struct Folder {
    count: u32,
    remaining: u32,
    directories: BTreeSet<Vec<String>>,
    entry: Option<Entry>,
}

enum Entry {
    Directory,
    File { start: u64, expected: Option<u64> },
}

fn valid_component(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 200
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
        && sanitize_filename(name) == name
}

impl Folder {
    // Bound both actual bytes and the tar headers, padding and long names.
    pub(super) fn allows(&self, total: u64) -> bool {
        total <= MAX_BYTES - 1024 - 4096 * self.count as u64
    }

    pub(super) fn writable(&self, total: u64) -> bool {
        self.allows(total)
            && matches!(
                self.entry,
                Some(Entry::File { start, expected }) if expected.is_none_or(|n| total - start <= n)
            )
    }

    pub(super) fn complete(&self) -> bool {
        self.entry.is_none() && self.remaining == 0
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn begin_folder(
        &self,
        destination: String,
        name: String,
        count: u32,
    ) -> Result<Arc<MobileTransfer>> {
        self.begin_folder_for(UploadTarget::Conversation(destination), name, count)
    }
}

impl MobileSession {
    pub(super) fn begin_folder_for(
        &self,
        target: UploadTarget,
        name: String,
        count: u32,
    ) -> Result<Arc<MobileTransfer>> {
        if !valid_component(&name) || count > MAX_ENTRIES {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, _| {
            if let UploadTarget::Conversation(destination) = &target {
                s.forward_target(destination.clone())?;
            }
            let dir = s.stage_dir()?;
            let path = dir.path().join(name);
            fs::create_dir(&path).map_err(unavailable)?;
            let folder = Folder {
                count,
                remaining: count,
                directories: BTreeSet::from([Vec::new()]),
                entry: None,
            };
            Ok(s.stream(
                dir,
                None,
                Some(Upload {
                    target,
                    path,
                    media: false,
                    protection: None,
                    written: 0,
                    sticker: false,
                    saved: None,
                    folder: Some(folder),
                }),
            ))
        })
    }
}

impl MobileTransfer {
    fn edit_folder(&self, edit: impl FnOnce(&mut Stream) -> Result<()>) -> Result<()> {
        self.active()?;
        let mut slot = self.stream.try_lock().map_err(|_| MobileError::Busy)?;
        let stream = slot.as_mut().ok_or(MobileError::Locked)?;
        if let Err(error) = edit(stream) {
            self.cancel();
            return Err(error);
        }
        self.active()
    }
}

#[uniffi::export]
impl MobileTransfer {
    pub fn folder_entry(
        &self,
        names: Vec<String>,
        directory: bool,
        size: Option<u64>,
    ) -> Result<()> {
        self.edit_folder(|stream| {
            let upload = stream.upload.as_mut().ok_or(MobileError::InvalidInput)?;
            let folder = upload.folder.as_mut().ok_or(MobileError::InvalidInput)?;
            if folder.remaining == 0
                || folder.entry.is_some()
                || !(1..=MAX_DEPTH).contains(&names.len())
                || names.iter().any(|v| !valid_component(v))
                || names.join("/").len() > MAX_RELATIVE_BYTES
                || !folder.directories.contains(&names[..names.len() - 1])
                || directory && size.is_some()
                || !folder.allows(upload.written.saturating_add(size.unwrap_or_default()))
            {
                return Err(MobileError::InvalidInput);
            }
            let mut path = upload.path.clone();
            path.extend(&names);
            folder.entry = Some(if directory {
                fs::create_dir(path).map_err(unavailable)?;
                folder.directories.insert(names);
                Entry::Directory
            } else {
                stream.file = Some(File::create_new(path).map_err(unavailable)?);
                Entry::File {
                    start: upload.written,
                    expected: size,
                }
            });
            Ok(())
        })
    }

    pub fn finish_entry(&self) -> Result<()> {
        self.edit_folder(|stream| {
            let upload = stream.upload.as_mut().ok_or(MobileError::InvalidInput)?;
            let folder = upload.folder.as_mut().ok_or(MobileError::InvalidInput)?;
            if let Entry::File {
                start,
                expected: Some(n),
            } = folder.entry.take().ok_or(MobileError::InvalidInput)?
                && upload.written - start != n
            {
                return Err(MobileError::InvalidInput);
            }
            stream.file.take();
            folder.remaining -= 1;
            Ok(())
        })
    }
}
