//! Signed-out enrollment never advertises a provisional account. Candidates
//! and the fresh device identity live only for one foreground attempt.
use super::{MobileError, Result, login::record_revision, new_runtime};
use mesh_talk_core::{
    identity::device::DeviceIdentity,
    node::{DeviceEnrollment, EnrollmentSource},
};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{runtime::Runtime, sync::Notify};
use zeroize::Zeroizing;

#[derive(uniffi::Record)]
pub struct LinkSource {
    pub display_name: String,
    pub account_id: String,
    pub device_id: String,
}

#[derive(uniffi::Object)]
pub struct MobileEnrollment {
    root: PathBuf,
    runtime: Runtime,
    device: DeviceEnrollment,
    sources: Mutex<Vec<EnrollmentSource>>,
    finished: AtomicBool,
    canceled: Notify,
}

impl MobileEnrollment {
    fn active(&self) -> Result<()> {
        if self.finished.load(Ordering::Acquire) {
            return Err(MobileError::Locked);
        }
        if self
            .root
            .join("profile")
            .try_exists()
            .map_err(|_| MobileError::Profile)?
        {
            return Err(MobileError::Profile);
        }
        Ok(())
    }

    pub(super) fn set_sources(&self, sources: Vec<EnrollmentSource>) -> Result<Vec<LinkSource>> {
        self.active()?;
        let mapped = sources
            .iter()
            .map(|s| LinkSource {
                display_name: s.name().to_owned(),
                account_id: s.account_id(),
                device_id: s.public_identity().user_id(),
            })
            .collect();
        *self.sources.try_lock().map_err(|_| MobileError::Busy)? = sources;
        Ok(mapped)
    }
}

#[uniffi::export]
impl MobileEnrollment {
    #[uniffi::constructor]
    pub fn begin(root: String) -> Result<Arc<Self>> {
        if root.is_empty() {
            return Err(MobileError::InvalidInput);
        }
        let this = Self {
            root: root.into(),
            runtime: new_runtime()?,
            device: DeviceEnrollment::new(DeviceIdentity::generate()),
            sources: Mutex::new(Vec::new()),
            finished: AtomicBool::new(false),
            canceled: Notify::new(),
        };
        this.active()?;
        Ok(Arc::new(this))
    }

    pub fn scan(&self) -> Result<Vec<LinkSource>> {
        self.active()?;
        self.sources
            .try_lock()
            .map_err(|_| MobileError::Busy)?
            .clear();
        let sources = self.runtime.block_on(async {
            tokio::select! {
                _ = self.canceled.notified() => Err(MobileError::Locked),
                sources = self.device.probe_sources(&[], Duration::from_secs(3)) =>
                    sources.map_err(|_| MobileError::Network),
            }
        })?;
        self.set_sources(sources)
    }

    /// Pin both identifiers to the signed discovery result. Kotlin cannot
    /// supply an address, a key, or a purported account credential.
    pub fn join(
        &self,
        account_id: String,
        device_id: String,
        code: String,
        include_history: bool,
    ) -> Result<String> {
        let code = Zeroizing::new(code);
        self.active()?;
        let source = self
            .sources
            .try_lock()
            .map_err(|_| MobileError::Busy)?
            .iter()
            .find(|s| s.account_id() == account_id && s.public_identity().user_id() == device_id)
            .cloned()
            .ok_or(MobileError::Unavailable)?;
        let enrolled = self.runtime.block_on(async {
            tokio::select! {
                _ = self.canceled.notified() => Err(MobileError::Locked),
                result = self.device.enroll(&source, &code, include_history) =>
                    result.map_err(|_| MobileError::Pairing),
            }
        })?;
        self.active()?;
        let _enter = self.runtime.enter();
        let stage = tempfile::tempdir_in(&self.root).map_err(|_| MobileError::Profile)?;
        let login_root = stage.path().join("login");
        let staged =
            mesh_talk_app::stage_device(&enrolled, &login_root, |_| stage.path().join("node"))
                .map_err(|_| MobileError::Profile)?;
        record_revision(&login_root, enrolled.access_snapshot().revision())?;
        fs::rename(login_root, staged.directory.join("login")).map_err(|_| MobileError::Profile)?;
        self.active()?;
        // Cancellation and publication have one linearization point. Nothing
        // blocks the UI behind the network, KDF, or profile I/O.
        if self.finished.swap(true, Ordering::AcqRel) {
            return Err(MobileError::Locked);
        }
        fs::rename(staged.directory, self.root.join("profile"))
            .map_err(|_| MobileError::Profile)?;
        Ok(staged.login.login_name.clone())
    }

    pub fn cancel(&self) {
        self.finished.store(true, Ordering::Release);
        self.canceled.notify_one();
    }
}
