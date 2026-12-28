//! Android profile upgrades share the existing single-writer lease. Reopen
//! and compare the encrypted replacement before changing the live path.
use super::{MobileError, Result, unavailable};
use mesh_talk_core::storage::record_log::EncryptedRecordLog;
use serde::{Serialize, de::DeserializeOwned};
use std::{fs, io::Read, path::Path};

pub(super) fn has_header(path: &Path, legacy: &[u8; 6]) -> Result<bool> {
    let mut magic = [0; 6];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .map_err(unavailable)?;
    Ok(&magic == legacy)
}

pub(super) fn publish<T: Serialize + DeserializeOwned + PartialEq>(
    path: &Path,
    password: &str,
    magic: &[u8; 6],
    next: &T,
) -> Result<()> {
    let stage = path.with_extension("upgrading");
    if stage.try_exists().map_err(unavailable)? {
        fs::remove_file(&stage).map_err(unavailable)?;
    }
    let write = || -> Result<()> {
        let (mut file, _) =
            EncryptedRecordLog::<T>::open(&stage, password, magic).map_err(unavailable)?;
        file.append_durable(next).map_err(unavailable)?;
        drop(file);
        let (_, saved) =
            EncryptedRecordLog::<T>::open(&stage, password, magic).map_err(unavailable)?;
        if saved.as_slice() != std::slice::from_ref(next) {
            return Err(MobileError::Unavailable);
        }
        fs::rename(&stage, path).map_err(unavailable)
    };
    let outcome = write();
    if outcome.is_err() {
        let _ = fs::remove_file(stage);
    }
    outcome
}
