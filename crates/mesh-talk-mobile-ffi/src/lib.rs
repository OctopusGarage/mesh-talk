//! Single-profile host for the Android application. Kotlin serializes calls on
//! a background dispatcher. Only the core owns encrypted history and delivery.
#![cfg(feature = "participant")]
mod chat;
mod profile;
#[cfg(test)]
mod tests;

use chat::{Draft, Message};
use mesh_talk_core::transport::net::DEFAULT_DISCOVERY_PORT;
use profile::State;
use std::sync::{Arc, Mutex};
use tokio::runtime::Runtime;
use zeroize::Zeroizing;

uniffi::setup_scaffolding!();

#[derive(Debug, PartialEq, thiserror::Error, uniffi::Error)]
pub enum MobileError {
    #[error("Unlock the profile first")]
    Locked,
    #[error("Could not open the encrypted profile")]
    Profile,
    #[error("Invalid input")]
    InvalidInput,
    #[error("Local network unavailable")]
    Network,
    #[error("The conversation changed or is unavailable")]
    Unavailable,
    #[error("A different message already used this request")]
    Conflict,
    #[error("The profile is busy")]
    Busy,
}

type Result<T> = std::result::Result<T, MobileError>;

#[derive(Debug, PartialEq, uniffi::Record)]
pub struct PhoneIdentity {
    pub display_name: String,
    pub account_id: String,
    pub device_id: String,
    pub connected: bool,
    pub invisible: bool,
}

/// Wake only. The receiver must return immediately, without reading the session.
#[uniffi::export(with_foreign)]
pub trait MobileChanges: Send + Sync {
    fn changed(&self);
}

#[derive(uniffi::Object)]
pub struct MobileSession {
    state: Mutex<Option<State>>,
    runtime: Runtime,
}

impl MobileSession {
    // No callback needs this gate. Reject concurrent calls, including re-entry
    // from a foreign listener, instead of waiting behind a network operation.
    fn access<T>(&self, f: impl FnOnce(&mut State, &Runtime) -> Result<T>) -> Result<T> {
        let mut slot = self.state.try_lock().map_err(|_| MobileError::Busy)?;
        let _enter = self.runtime.enter();
        f(slot.as_mut().ok_or(MobileError::Locked)?, &self.runtime)
    }
}

#[uniffi::export]
impl MobileSession {
    #[uniffi::constructor]
    pub fn open(root: String, password: String, new_name: Option<String>) -> Result<Arc<Self>> {
        let password = Zeroizing::new(password);
        if root.is_empty()
            || password.len() < 8
            || password.len() > 1024
            || password.trim().is_empty()
        {
            return Err(MobileError::InvalidInput);
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .build()
            .map_err(|_| MobileError::Unavailable)?;
        let state = {
            let _enter = runtime.enter();
            State::open(root.into(), password, new_name)?
        };
        Ok(Arc::new(Self {
            state: Mutex::new(Some(state)),
            runtime,
        }))
    }

    pub fn identity(&self) -> Result<PhoneIdentity> {
        self.access(|s, _| Ok(s.identity()))
    }

    pub fn connect(&self, changes: Arc<dyn MobileChanges>) -> Result<PhoneIdentity> {
        self.access(|s, runtime| {
            if s.lan.is_none() {
                s.connect(runtime, DEFAULT_DISCOVERY_PORT)?;
                s.observe(changes);
            }
            Ok(s.identity())
        })
    }

    pub fn rescan(&self) -> Result<()> {
        self.access(|s, _| {
            s.lan
                .as_ref()
                .ok_or(MobileError::Network)?
                .trigger_discovery();
            Ok(())
        })
    }

    pub fn set_invisible(&self, invisible: bool) -> Result<()> {
        self.access(|s, runtime| {
            s.lan.as_ref().ok_or(MobileError::Network)?;
            runtime
                .block_on(s.node.set_invisible(invisible))
                .map_err(|_| MobileError::Network)
        })
    }

    pub fn inbox(&self) -> Result<chat::Inbox> {
        self.access(|s, _| s.refresh())
    }

    pub fn history(&self, account: String, limit: u32) -> Result<Vec<Message>> {
        self.access(|s, _| s.history(&account, limit))
    }

    pub fn draft(&self, account: String) -> Result<Draft> {
        self.access(|s, _| s.draft(&account))
    }

    pub fn save_draft(
        &self,
        account: String,
        text: String,
        reply_to: Option<String>,
    ) -> Result<()> {
        self.access(|s, _| s.save_draft(&account, text, reply_to))
    }

    pub fn send(
        &self,
        account: String,
        text: String,
        reply_to: Option<String>,
        request_id: String,
    ) -> Result<String> {
        self.access(|s, runtime| s.send(runtime, account, text, reply_to, request_id))
    }

    /// Participant retirement permanently closes the core's work gate. Reopen
    /// the same profile offline only after all workers and the old writer exit.
    pub fn disconnect(&self) -> Result<()> {
        let mut slot = self.state.try_lock().map_err(|_| MobileError::Busy)?;
        let _enter = self.runtime.enter();
        if slot.as_ref().is_some_and(|s| s.lan.is_some()) {
            let (root, password) = slot
                .take()
                .ok_or(MobileError::Locked)?
                .stop(&self.runtime)?;
            *slot = Some(State::open(root, password, None)?);
        }
        Ok(())
    }

    pub fn lock(&self) -> Result<()> {
        let mut slot = self.state.try_lock().map_err(|_| MobileError::Busy)?;
        if let Some(state) = slot.take() {
            state.stop(&self.runtime)?;
        }
        Ok(())
    }
}

impl Drop for MobileSession {
    fn drop(&mut self) {
        if let Some(state) = self
            .state
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = state.stop(&self.runtime);
        }
    }
}
