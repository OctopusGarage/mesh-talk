//! Single-session host for the Android application. Kotlin serializes calls on
//! a background dispatcher. Only the core owns encrypted history and delivery.
#![cfg(feature = "participant")]
mod adoption;
mod appearance;
mod chat;
pub use chat::{
    CallCheckpoint, CallDetails, CallDispatch, CallLine, CallResult, DirectSignal, HistoryStorage,
    IncomingCallSignal, IncomingVoiceSignal, MobileConference, VoiceSignal,
};
mod call_ice;
mod device_activity;
mod devices;
mod edit_profile;
mod enrollment;
mod login;
pub use call_ice::{CallIceEndpoint, CallIceSetup};
mod offices;
pub use offices::{OfficePolicy, OfficeSummary};
mod profile;
mod profiles;
mod rebinding;
mod recovery;
pub use recovery::{ArchiveSummary, MobileArchive, new_archive_key};
mod routed;
mod translation;
pub use translation::{
    TranslationPost, google_translation_post, google_translation_text, translation_targets,
};
mod trust;
pub use rebinding::MobileAccountSwitch;
pub use trust::ContactVerification;
#[cfg(test)]
mod tests;

pub use appearance::{AppearanceField, PhoneAppearance};
pub use chat::attachments::{
    AttachmentStatus, DriveAccess, DriveEdit, DriveFolder, DriveGrant, DriveItem, DrivePeer,
    DrivePeers, DriveRead, DriveRevision, FileCard, FileConsent, MobileStickerPack, MobileTransfer,
    PersonalDrive, SavedSticker, SavedStickerRef, SharedDriveFile, SharedDrivePage, StickerCard,
    StickerFrame, StickerPackInfo, StickerPage, sticker_animation,
};
pub use chat::groups::{
    AnnouncementChange, GroupAction, GroupField, GroupInfo, GroupMember, GroupMetadata,
    GroupMetadataValue, GroupPage, GroupRole, GroupRoute, GroupStatus, GroupUpdate,
    MobileGroupCreation, OperationState, TemporaryRule, TemporaryWindow,
};
pub use chat::{ContactAccess, PermissionAction, PermissionReview, PersonalPolicy, ReplyAccess};
pub use chat::{ContactChange, ContactReview, ManagedContact, ManagedContacts};
pub use chat::{
    ContactLabel, ContactProfile, ForwardOutcome, ForwardSelection, ForwardedLine, ForwardedRecord,
    SearchTargets,
};
use chat::{Draft, Message};
pub use chat::{
    FavoriteAttachmentRef, FavoriteCard, FavoriteLine, FavoritePage, FavoriteVersion, FollowUpItem,
    FollowUpPage, FollowUpRef, FollowUpTarget, MessageMatches, MessageWindow, PendingSend,
    ReactionCount, ReactionCounts,
};
pub use devices::{AccessProblem, DeviceOverview, DeviceProgress, SyncOption, SyncProgress};
pub use edit_profile::MyProfile;
pub use enrollment::{LinkSource, MobileEnrollment};
use login::LocalLogin;
pub use login::security::{
    AuthenticatorSetup, DeviceUnlockBinding, MobileSecurity, SecurityStatus,
};
use mesh_talk_core::transport::net::DEFAULT_DISCOVERY_PORT;
use profile::State;
use profiles::PhoneStore;
pub use profiles::{LocalProfiles, local_profiles};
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
    #[error("The login name or account is already used on this phone")]
    AccountExists,
    #[error("Invalid input")]
    InvalidInput,
    #[error("Verify the account with an authenticator or recovery code")]
    SecondFactor,
    #[error("Could not verify the device invitation")]
    Pairing,
    #[error("Local network unavailable")]
    Network,
    #[error("The conversation changed or is unavailable")]
    Unavailable,
    #[error("A different message already used this request")]
    Conflict,
    #[error("The profile is busy")]
    Busy,
    #[error("The temporary chat has ended")]
    ChatEnded,
}

type Result<T> = std::result::Result<T, MobileError>;

#[derive(Debug, PartialEq, uniffi::Record)]
pub struct PhoneIdentity {
    pub display_name: String,
    pub login_name: Option<String>,
    pub account_id: String,
    pub device_id: String,
    pub connected: bool,
    pub invisible: bool,
    pub routed: bool,
    pub offices: OfficePolicy,
}

/// Wake only. The receiver must return immediately, without reading the session.
#[uniffi::export(with_foreign)]
pub trait MobileChanges: Send + Sync {
    fn changed(&self);
    fn devices_changed(&self);
    fn files_changed(&self);
}

#[derive(uniffi::Object)]
pub struct MobileSession {
    state: Mutex<Option<State>>,
    runtime: Runtime,
}

fn new_runtime() -> Result<Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .map_err(|_| MobileError::Unavailable)
}

impl MobileSession {
    fn start(
        root: String,
        password: String,
        open: impl FnOnce(std::path::PathBuf, Zeroizing<String>) -> Result<State>,
    ) -> Result<Arc<Self>> {
        let password = Zeroizing::new(password);
        if root.is_empty() || password.trim().is_empty() || password.len() > 1024 {
            return Err(MobileError::InvalidInput);
        }
        let runtime = new_runtime()?;
        let state = {
            let _enter = runtime.enter();
            open(root.into(), password)?
        };
        Ok(Arc::new(Self {
            state: Mutex::new(Some(state)),
            runtime,
        }))
    }

    fn sign_in_bound(
        root: String,
        login_name: String,
        password: String,
        proof: Option<String>,
        expected: Option<DeviceUnlockBinding>,
    ) -> Result<Arc<Self>> {
        let proof = proof.map(Zeroizing::new);
        Self::start(root, password, |root, password| {
            let (profile, hint) = PhoneStore::named(&root, &login_name)?;
            if expected
                .as_ref()
                .is_some_and(|key| key.account_id != hint.account_id)
            {
                return Err(MobileError::Conflict);
            }
            let path = profile.directory.join("login");
            let (login, storage) = LocalLogin::authenticate(&path, &login_name, &password)?;
            let mut state = State::resume(profile, storage, Some(login))?;
            if state.node.account_id() != hint.account_id {
                return Err(MobileError::Profile);
            }
            if state.apply_login()? {
                // A newer signed revision may have been persisted just before
                // process death. The old password must not open the new login.
                LocalLogin::authenticate(&path, &login_name, &password)?;
            }
            // Reject stale slots before consuming a one-time proof.
            if let Some(key) = expected
                && key != DeviceUnlockBinding::current(&state)?
            {
                return Err(MobileError::Conflict);
            }
            state.verify_factor(proof.as_ref().map(|value| value.as_str()))?;
            Ok(state)
        })
    }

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
        Self::start(root, password, |root, password| {
            State::open(root, password, new_name, None)
        })
    }

    #[uniffi::constructor]
    pub fn register(
        root: String,
        login_name: String,
        password: String,
        display_name: String,
    ) -> Result<Arc<Self>> {
        Self::start(root, password, |root, password| {
            State::open(root, password, Some(display_name), Some(login_name))
        })
    }

    #[uniffi::constructor]
    pub fn sign_in(
        root: String,
        login_name: String,
        password: String,
        proof: Option<String>,
    ) -> Result<Arc<Self>> {
        Self::sign_in_bound(root, login_name, password, proof, None)
    }

    #[uniffi::constructor]
    pub fn sign_in_on_device(
        root: String,
        login_name: String,
        password: String,
        proof: Option<String>,
        expected: DeviceUnlockBinding,
    ) -> Result<Arc<Self>> {
        Self::sign_in_bound(root, login_name, password, proof, Some(expected))
    }

    pub fn start_linking(&self, login_name: String, password: String) -> Result<String> {
        self.start_linking_with_sync(login_name, password, false)
    }

    pub fn start_linking_with_sync(
        &self,
        login_name: String,
        password: String,
        sync_all: bool,
    ) -> Result<String> {
        let password = Zeroizing::new(password);
        self.access(|s, _| s.invite(&login_name, &password, sync_all))
    }

    pub fn stop_linking(&self) -> Result<()> {
        self.access(|s, _| {
            s.node.stop_linking();
            Ok(())
        })
    }

    /// Authenticate the existing device without opening a second participant.
    /// Reconcile linked changes before spending a one-use recovery code.
    pub fn verify_messaging_return(&self, password: String, proof: Option<String>) -> Result<()> {
        let password = Zeroizing::new(password);
        let proof = proof.map(Zeroizing::new);
        self.access(|s, _| {
            s.apply_login()?;
            s.verify_local_password(&password)?;
            if s.login.is_some() {
                s.verify_factor(proof.as_ref().map(|value| value.as_str()))?;
            }
            Ok(())
        })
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
        self.inbox_page(false, None, None)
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
        self.send_text(account, text, reply_to, request_id, None)
    }

    pub fn send_text(
        &self,
        account: String,
        text: String,
        reply_to: Option<String>,
        request_id: String,
        expires_at_ms: Option<u64>,
    ) -> Result<String> {
        self.access(|s, runtime| {
            s.send(
                runtime,
                account,
                text,
                chat::TextOrigin::Composer {
                    reply_to,
                    expires_at_ms,
                    protection: None,
                },
                request_id,
            )
        })
    }

    /// Share one confirmed text with a fresh device-bound operation ID.
    /// None indicates direct local acceptance. Group execution can be pending.
    pub fn share_text(
        &self,
        destination: String,
        text: String,
        request: String,
    ) -> Result<Option<GroupStatus>> {
        if destination.len() == 32 {
            self.access(|s, runtime| {
                s.send(runtime, destination, text, chat::TextOrigin::Share, request)?;
                Ok(None)
            })
        } else {
            self.submit_group_text(destination, request, text, chat::TextOrigin::Share)
                .map(Some)
        }
    }

    /// Participant retirement permanently closes the core's work gate. Reopen
    /// the same profile offline only after all workers and the old writer exit.
    pub fn disconnect(&self) -> Result<()> {
        let mut slot = self.state.try_lock().map_err(|_| MobileError::Busy)?;
        let _enter = self.runtime.enter();
        if slot.as_ref().is_some_and(|s| s.lan.is_some()) {
            let draft_base = slot.as_mut().and_then(|s| s.draft_base.take());
            let (root, password, login) = slot
                .take()
                .ok_or(MobileError::Locked)?
                .stop(&self.runtime)?;
            let mut reopened = State::resume(root, password, login)?;
            reopened.draft_base = draft_base;
            *slot = Some(reopened);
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
