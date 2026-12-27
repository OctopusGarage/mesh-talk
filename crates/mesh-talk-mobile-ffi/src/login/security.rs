//! A security editor is a single foreground authorization. Its cancellation
//! never queues behind a KDF, a disk write, or the session I/O dispatcher.
use super::{LocalLogin, invalid, manager, record_revision};
use crate::{MobileError, MobileSession, Result, State};
use mesh_talk_core::identity::{
    account_security::{AccountSecurity, PendingEnrollment},
    errors::IdentityError,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

/// Public binding inside the OS-sealed local credential. This is a constraint
/// on normal login and never authorizes access by itself.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeviceUnlockBinding {
    pub account_id: String,
    pub device_id: String,
    pub revision: u64,
}

impl DeviceUnlockBinding {
    pub(crate) fn current(state: &State) -> Result<Self> {
        Ok(Self {
            account_id: state.node.account_id(),
            device_id: state.node.user_id(),
            revision: state.login.as_ref().ok_or(MobileError::Profile)?.revision,
        })
    }
}

#[derive(uniffi::Record)]
pub struct SecurityStatus {
    pub enabled: bool,
    pub generation: u64,
    pub recovery_remaining: u32,
    pub sync_pending: bool,
}

#[derive(uniffi::Record)]
pub struct AuthenticatorSetup {
    pub manual_seed: String,
    pub recovery_codes: Vec<String>,
}

struct Setup {
    enrollment: PendingEnrollment,
    expires: Instant,
}

#[derive(uniffi::Object)]
pub struct MobileSecurity {
    revision: u64,
    closed: AtomicBool,
    pending: Mutex<Option<Setup>>,
}

#[uniffi::export]
impl MobileSecurity {
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn cancel(&self) {
        self.closed.store(true, Ordering::Release);
        self.pending.lock().unwrap().take();
    }
}

fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(invalid)?
        .as_secs())
}

impl MobileSecurity {
    fn check<'a>(&self, state: &'a State) -> Result<&'a LocalLogin> {
        let login = state.login.as_ref().ok_or(MobileError::Profile)?;
        if self.closed.load(Ordering::Acquire)
            || !std::ptr::eq(state.security_editor.as_ptr(), self)
            || state.node.native_link_pending()
            || login.revision != self.revision
            || state
                .node
                .account_access_snapshot()
                .as_ref()
                .map_or(0, |v| v.revision())
                != self.revision
        {
            return Err(MobileError::Conflict);
        }
        Ok(login)
    }

    pub(crate) fn admit(&self, state: &State) -> std::result::Result<(), IdentityError> {
        if self.check(state).is_err() || self.closed.swap(true, Ordering::AcqRel) {
            return Err(IdentityError::EnrollmentExpired);
        }
        Ok(())
    }

    pub(crate) fn verify(&self, state: &State, password: &str) -> Result<()> {
        self.check(state)?.verify_password(
            &state.profile.directory.join("login"),
            password,
            &state.password,
        )?;
        self.check(state).map(|_| ())
    }

    fn begin(&self, state: &State, password: &str) -> Result<AuthenticatorSetup> {
        self.pending.lock().unwrap().take();
        self.verify(state, password)?;
        let login = self.check(state)?;
        let expires = Instant::now() + Duration::from_secs(600);
        let enrollment = manager(&state.profile.directory.join("login"))
            .begin_account_totp_if_disabled(&login.owner, &login.identity_password, now()?)
            .map_err(|e| match e {
                IdentityError::TotpAlreadyEnabled => MobileError::Conflict,
                _ => MobileError::Profile,
            })?;
        self.check(state)?;
        let mut slot = self.pending.lock().unwrap();
        if self.closed.load(Ordering::Acquire) || Instant::now() >= expires {
            return Err(MobileError::Conflict);
        }
        let setup = AuthenticatorSetup {
            manual_seed: mesh_talk_app::authenticator_seed(enrollment.secret.as_ref()),
            recovery_codes: enrollment.recovery_codes.to_vec(),
        };
        *slot = Some(Setup {
            enrollment,
            expires,
        });
        Ok(setup)
    }

    fn confirm(&self, state: &State, proof: &str) -> Result<()> {
        let login = self.check(state)?;
        let pending = self
            .pending
            .lock()
            .unwrap()
            .take()
            .ok_or(MobileError::Conflict)?;
        if Instant::now() >= pending.expires {
            return Err(MobileError::Conflict);
        }
        let result = manager(&state.profile.directory.join("login")).confirm_account_totp_if(
            &login.owner,
            &login.identity_password,
            pending.enrollment.clone(),
            proof,
            now()?,
            |commit| {
                if Instant::now() >= pending.expires {
                    return Err(IdentityError::EnrollmentExpired);
                }
                self.admit(state)?;
                commit()
            },
        );
        match result {
            Ok(()) => Ok(()),
            Err(IdentityError::InvalidEnrollmentCode) => {
                self.check(state)?;
                let mut slot = self.pending.lock().unwrap();
                if self.closed.load(Ordering::Acquire) || Instant::now() >= pending.expires {
                    return Err(MobileError::Conflict);
                }
                *slot = Some(pending);
                Err(MobileError::SecondFactor)
            }
            Err(IdentityError::EnrollmentExpired | IdentityError::TotpAlreadyEnabled) => {
                Err(MobileError::Conflict)
            }
            Err(_) => Err(MobileError::Profile),
        }
    }

    fn disable(&self, state: &State, password: &str, proof: &str) -> Result<()> {
        self.pending.lock().unwrap().take();
        self.verify(state, password)?;
        let login = self.check(state)?;
        manager(&state.profile.directory.join("login"))
            .replace_account_totp_if(
                &login.owner,
                &login.identity_password,
                proof,
                None,
                now()?,
                |commit| {
                    self.admit(state)?;
                    commit()
                },
            )
            .map_err(|error| match error {
                IdentityError::EnrollmentExpired => MobileError::Conflict,
                _ => MobileError::SecondFactor,
            })
    }
}

impl State {
    pub(crate) fn cancel_security_editor(&self) {
        if let Some(editor) = self.security_editor.upgrade() {
            editor.cancel();
        }
    }

    fn current_security(&self) -> Result<AccountSecurity> {
        let login = self.login.as_ref().ok_or(MobileError::Profile)?;
        manager(&self.profile.directory.join("login"))
            .export_account_security(&login.owner, &login.identity_password)
            .map_err(invalid)
    }

    // The encrypted identity manager commits first, including local proof
    // consumption. Only the policy can cross devices. A private login is
    // created on first linking, never just for opening a settings screen.
    fn security_result(&mut self, publish: bool) -> Result<SecurityStatus> {
        let local = self.current_security()?;
        let mut status = SecurityStatus {
            enabled: local.totp.is_some(),
            generation: local.generation,
            recovery_remaining: local.totp.as_ref().map_or(0, |totp| {
                totp.recovery_hashes
                    .iter()
                    .filter(|hash| !local.consumed_recovery.contains(hash))
                    .count() as u32
            }),
            sync_pending: false,
        };
        let Some(snapshot) = self.node.account_access_snapshot() else {
            return Ok(status);
        };
        let login = self.login.as_mut().ok_or(MobileError::Profile)?;
        if snapshot.revision() != login.revision {
            status.sync_pending = true;
            return Ok(status);
        }
        if local.generation == 0 {
            return Ok(status);
        }
        let Some(payload) = mesh_talk_app::prepare_security_update(&snapshot, local.into_policy())
            .map_err(|_| MobileError::Conflict)?
        else {
            return Ok(status);
        };
        status.sync_pending = true;
        if publish
            && let Ok(updated) = self
                .node
                .publish_account_access_at_revision(payload.to_vec(), login.revision)
        {
            // A failed local stamp can be installed idempotently on reopen.
            if record_revision(&self.profile.directory.join("login"), updated.revision()).is_ok() {
                login.revision = updated.revision();
            }
            status.sync_pending = false;
        }
        Ok(status)
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn verify_device_unlock(
        &self,
        editor: Arc<MobileSecurity>,
        password: String,
    ) -> Result<DeviceUnlockBinding> {
        let password = Zeroizing::new(password);
        self.access(|state, _| {
            editor.verify(state, &password)?;
            DeviceUnlockBinding::current(state)
        })
    }

    pub fn security_status(&self) -> Result<SecurityStatus> {
        self.access(|state, _| {
            state.apply_login()?;
            state.security_result(false)
        })
    }

    pub fn security_editor(&self, account_id: String) -> Result<Arc<MobileSecurity>> {
        self.access(|state, _| {
            state.apply_login()?;
            if state.node.account_id() != account_id || state.node.native_link_pending() {
                return Err(MobileError::Conflict);
            }
            state.cancel_security_editor();
            let editor = Arc::new(MobileSecurity {
                revision: state.login.as_ref().map_or(0, |login| login.revision),
                closed: AtomicBool::new(false),
                pending: Mutex::new(None),
            });
            state.security_editor = Arc::downgrade(&editor);
            Ok(editor)
        })
    }

    /// Name an old password-only user without issuing a pairing invitation.
    pub fn add_login(
        &self,
        editor: Arc<MobileSecurity>,
        login_name: String,
        password: String,
    ) -> Result<crate::PhoneIdentity> {
        let password = Zeroizing::new(password);
        self.access(|state, _| {
            if state.login.is_some()
                || state.node.account_access_snapshot().is_some()
                || state.node.native_link_pending()
                || editor.is_closed()
                || !std::ptr::eq(state.security_editor.as_ptr(), Arc::as_ptr(&editor))
            {
                return Err(MobileError::Conflict);
            }
            state.verify_or_install_login(&login_name, &password, || {
                if editor.closed.swap(true, Ordering::AcqRel) {
                    return Err(MobileError::Conflict);
                }
                Ok(())
            })?;
            Ok(state.identity())
        })
    }

    pub fn begin_authenticator(
        &self,
        editor: Arc<MobileSecurity>,
        password: String,
    ) -> Result<AuthenticatorSetup> {
        let password = Zeroizing::new(password);
        self.access(|state, _| editor.begin(state, &password))
    }

    pub fn confirm_authenticator(
        &self,
        editor: Arc<MobileSecurity>,
        proof: String,
    ) -> Result<SecurityStatus> {
        let proof = Zeroizing::new(proof);
        self.access(|state, _| {
            editor.confirm(state, proof.trim())?;
            state.security_result(true)
        })
    }

    pub fn disable_authenticator(
        &self,
        editor: Arc<MobileSecurity>,
        password: String,
        proof: String,
    ) -> Result<SecurityStatus> {
        let password = Zeroizing::new(password);
        let proof = Zeroizing::new(proof);
        self.access(|state, _| {
            editor.disable(state, &password, proof.trim())?;
            state.security_result(true)
        })
    }

    pub fn retry_security_sync(
        &self,
        editor: Arc<MobileSecurity>,
        password: String,
    ) -> Result<SecurityStatus> {
        let password = Zeroizing::new(password);
        self.access(|state, _| {
            editor.verify(state, &password)?;
            editor.admit(state).map_err(|_| MobileError::Conflict)?;
            state.security_result(true)
        })
    }
}

#[cfg(test)]
impl MobileSecurity {
    pub(crate) fn commit_local_for_test(&self, phone: &MobileSession) {
        phone
            .access(|s, _| self.confirm(s, &self.test_code()))
            .unwrap();
    }

    pub(crate) fn expire_for_test(&self) {
        self.pending.lock().unwrap().as_mut().unwrap().expires = Instant::now();
    }

    pub(crate) fn test_code(&self) -> String {
        let slot = self.pending.lock().unwrap();
        let key = ring::hmac::Key::new(
            ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            slot.as_ref().unwrap().enrollment.secret.as_ref(),
        );
        let tag = ring::hmac::sign(&key, &(now().unwrap() / 30).to_be_bytes());
        let bytes = tag.as_ref();
        let offset = (bytes[19] & 15) as usize;
        let value = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
        format!("{:06}", value % 1_000_000)
    }
}
