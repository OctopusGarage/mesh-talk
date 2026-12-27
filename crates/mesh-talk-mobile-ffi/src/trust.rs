//! Only the installed phone observes and verifies contact devices. Core owns
//! the live certified bindings and the permission to recover private history.
use crate::{MobileError, MobileSession, Result, State};
use mesh_talk_app::trust::{TrustFile, set_verified, verified_fingerprints};
use mesh_talk_core::storage::record_log::EncryptedRecordLog;
use std::path::Path;

const MAGIC: &[u8; 6] = b"MTVER1";
const MAX_SNAPSHOT: usize = 4 * 1024 * 1024;

#[derive(uniffi::Record)]
pub struct ContactVerification {
    pub verified: Option<String>,
    pub devices: Vec<String>,
}

#[derive(Default)]
pub(super) struct DeviceTrust {
    file: Option<EncryptedRecordLog<Vec<u8>>>,
    saved: TrustFile,
}

fn invalid<T>(_: T) -> MobileError {
    MobileError::Profile
}

impl DeviceTrust {
    fn load(path: &Path, password: &str) -> Result<Self> {
        if !path.try_exists().map_err(invalid)? {
            return Ok(Self::default());
        }
        let (file, rows) =
            EncryptedRecordLog::<Vec<u8>>::open(path, password, MAGIC).map_err(invalid)?;
        let saved = match rows.as_slice() {
            [] => TrustFile::default(),
            [bytes] if bytes.len() <= MAX_SNAPSHOT => {
                serde_json::from_slice(bytes).map_err(invalid)?
            }
            _ => return Err(MobileError::Profile),
        };
        Ok(Self {
            file: Some(file),
            saved,
        })
    }

    fn persist(&mut self, path: &Path, password: &str, next: TrustFile) -> Result<()> {
        let bytes = serde_json::to_vec(&next).map_err(invalid)?;
        if bytes.len() > MAX_SNAPSHOT {
            return Err(MobileError::Unavailable);
        }
        if self.file.is_none() {
            let (file, records) =
                EncryptedRecordLog::<Vec<u8>>::open(path, password, MAGIC).map_err(invalid)?;
            if !records.is_empty() {
                return Err(MobileError::Conflict);
            }
            self.file = Some(file);
        }
        self.file
            .as_mut()
            .ok_or(MobileError::Profile)?
            .rewrite(&[bytes])
            .map_err(invalid)?;
        self.saved = next;
        Ok(())
    }
}

impl State {
    fn trust_path(&self) -> std::path::PathBuf {
        self.profile
            .directory
            .join(format!("verification-{}.log", self.node.account_id()))
    }

    pub(super) fn load_device_trust(&mut self) {
        // Corrupt trust state disables automatic pulls, without losing the
        // ability to open local history or overwriting the original file.
        self.trust = DeviceTrust::load(&self.trust_path(), &self.password).ok();
        let pins = self
            .trust
            .as_ref()
            .map(|store| verified_fingerprints(&store.saved))
            .unwrap_or_default();
        self.node.replace_verified_dm_pull_peers(pins);
    }

    fn contact_devices(&self, account: &str) -> Result<Vec<String>> {
        if account == self.node.account_id() || account.len() != 32 || hex::decode(account).is_err()
        {
            return Err(MobileError::InvalidInput);
        }
        if self.lan.is_none() {
            return Ok(Vec::new());
        }
        let mut devices: Vec<_> = self
            .node
            .cached_peer_snapshot()
            .map_err(invalid)?
            .into_iter()
            .filter(|peer| {
                !peer.post_office
                    && peer.account_id.as_deref() == Some(account)
                    && self.node.account_id_for_device(&peer.public).as_deref() == Some(account)
            })
            .map(|peer| peer.public.user_id())
            .collect();
        devices.sort();
        devices.dedup();
        devices.truncate(32);
        Ok(devices)
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn contact_verification(&self, account: String) -> Result<ContactVerification> {
        self.access(|s, _| {
            let file = &s.trust.as_ref().ok_or(MobileError::Profile)?.saved;
            Ok(ContactVerification {
                verified: file.verified_device(&account).map(str::to_owned),
                devices: s.contact_devices(&account)?,
            })
        })
    }

    /// Re-read the exact certificate and the old pin under the session
    /// writer. Removing a pin is also possible when its device is offline.
    pub fn change_verification(
        &self,
        account: String,
        expected: Option<String>,
        replacement: Option<String>,
    ) -> Result<()> {
        self.access(|s, _| {
            let path = s.trust_path();
            let mut next = s.trust.as_ref().ok_or(MobileError::Profile)?.saved.clone();
            if next.verified_device(&account) != expected.as_deref() {
                return Err(MobileError::Conflict);
            }
            if let Some(fingerprint) = replacement {
                if !s.contact_devices(&account)?.contains(&fingerprint) {
                    return Err(MobileError::Unavailable);
                }
                set_verified(&mut next, account, fingerprint);
            } else if !expected.is_some_and(|pin| next.forget_verification(&account, &pin)) {
                return Err(MobileError::InvalidInput);
            }
            let store = s.trust.as_mut().ok_or(MobileError::Profile)?;
            if let Err(error) = store.persist(&path, &s.password, next) {
                s.trust = None;
                s.node.replace_verified_dm_pull_peers(Vec::new());
                return Err(error);
            }
            s.node
                .replace_verified_dm_pull_peers(verified_fingerprints(&store.saved));
            Ok(())
        })
    }
}
