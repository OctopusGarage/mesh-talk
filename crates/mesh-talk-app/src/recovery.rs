//! Durability barriers for a private, freshly staged recovery tree.
//! Each host still owns authorization and the final atomic publication.
use std::{
    fs::{self, File},
    path::Path,
};

pub fn sync_directory(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub fn sync_tree(path: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            sync_tree(&entry.path())?;
        } else if kind.is_file() {
            // FlushFileBuffers needs a writable handle on Windows. These are
            // freshly staged files owned by this process; opening does not truncate.
            std::fs::OpenOptions::new()
                .write(true)
                .open(entry.path())?
                .sync_all()?;
        } else {
            return Err(std::io::Error::other("unexpected staged file type"));
        }
    }
    sync_directory(path)
}
