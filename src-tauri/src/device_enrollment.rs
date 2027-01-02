//! Accountless device enrollment; publication reuses the recovery transaction.

use crate::{
    chat_commands::NodeState,
    commands::{CommandError, LoginResult},
    services::auth_service::AuthError,
    shared_account_login::AccountLogin,
    state::AppState,
};
use mesh_talk_core::{
    identity::{device::DeviceIdentity, errors::IdentityError, manager::IdentityManager},
    node::{DeviceEnrollment, EnrolledDevice, EnrollmentSource, Node, SyncCategory},
    storage::file_manager::FileManager,
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Clone, Default)]
pub(crate) struct EnrollmentState(
    Arc<Mutex<Option<Attempt>>>,
    Arc<Mutex<Option<Verification>>>,
);

// At most one locally approved login awaits a second factor. Never return
// the credential to the WebView or store it in a saved session before proof.
struct Verification {
    id: String,
    source: String,
    generation: u64,
    deadline: std::time::Instant,
    remaining: u8,
    account: String,
    credentials: AccountLogin,
}

impl EnrollmentState {
    fn await_verification(&self, pending: Verification) -> Result<(), CommandError> {
        let id = pending.id.clone();
        let deadline = pending.deadline;
        let first = pending.remaining == 5;
        *self.1.lock().map_err(|_| expired())? = Some(pending);
        // Retries retain the initial deadline and share a single expiry task.
        if first {
            let slot = Arc::downgrade(&self.1);
            tokio::spawn(async move {
                tokio::time::sleep_until(deadline.into()).await;
                if let Some(owner) = slot.upgrade()
                    && let Ok(mut state) = owner.lock()
                    && state.as_ref().is_some_and(|v| v.id == id)
                {
                    *state = None;
                }
            });
        }
        Ok(())
    }

    fn take_verification(&self, id: &str, source: &str) -> Result<Verification, CommandError> {
        let mut state = self.1.lock().map_err(|_| expired())?;
        if !state
            .as_ref()
            .is_some_and(|v| v.id == id && v.source == source)
        {
            return Err(expired());
        }
        state
            .take()
            .filter(|v| std::time::Instant::now() < v.deadline)
            .ok_or_else(expired)
    }
}

struct Attempt {
    id: String,
    generation: u64,
    device: Arc<DeviceEnrollment>,
    probe_revision: u64,
    sources: Vec<(String, EnrollmentSource)>,
    logins: BTreeMap<String, Option<String>>,
    publishing: bool,
}

impl Attempt {
    // Invalidate the last selection before parsing addresses or waiting for
    // discovery. A failed or superseded scan must never revive old tickets.
    fn start_probe(&mut self) -> u64 {
        self.sources.clear();
        self.logins.clear();
        self.probe_revision = self.probe_revision.wrapping_add(1);
        self.probe_revision
    }
}

#[derive(Clone, Copy)]
struct Selection<'a> {
    enrollment_id: &'a str,
    source_id: &'a str,
    generation: u64,
}

#[derive(Serialize)]
pub struct EnrollmentStarted {
    id: String,
}
#[derive(Serialize)]
pub struct EnrollmentSourceInfo {
    id: String,
    device_id: String,
    account_id: String,
    nickname: String,
    addresses: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_login: Option<LocalLoginHint>,
}

#[derive(Serialize)]
struct LocalLoginHint {
    name: Option<String>,
}

fn already_local() -> CommandError {
    CommandError::LinkAlreadyLocal("This account is on this computer. Sign in to continue.".into())
}

// Only public aliases for verified source accounts are eligible. Never hold
// the enrollment or session mutex while waiting on the login namespace.
async fn local_logins(
    app: AppState,
    account_ids: Vec<String>,
) -> Result<BTreeMap<String, Option<String>>, CommandError> {
    if account_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    tokio::task::spawn_blocking(move || {
        app.auth_service()
            .identity_manager()
            .account_login_hints(&account_ids)
            .map_err(|_| CommandError::Io("Could not check local accounts".into()))
    })
    .await
    .map_err(|_| CommandError::Internal("Local account check stopped".into()))?
}

async fn enrollment_destination(
    app: &AppState,
    selection: Selection<'_>,
    source: &EnrollmentSource,
) -> Result<Option<String>, CommandError> {
    let account_id = source.account_id();
    let hints = local_logins(app.clone(), vec![account_id.clone()]).await?;
    let state = app.enrollment.0.lock().map_err(|_| expired())?;
    let attempt = state.as_ref().ok_or_else(expired)?;
    selected_source(attempt, selection)?;
    signed_out(app, selection.generation)?;
    match (attempt.logins.get(&account_id), hints.get(&account_id)) {
        (None, None) => Ok(None),
        (Some(Some(expected)), Some(Some(current))) if expected == current => {
            Ok(Some(current.clone()))
        }
        _ => Err(already_local()),
    }
}

fn selected_source<'a>(
    attempt: &'a Attempt,
    selection: Selection<'_>,
) -> Result<&'a EnrollmentSource, CommandError> {
    if attempt.id != selection.enrollment_id
        || attempt.generation != selection.generation
        || attempt.publishing
    {
        return Err(expired());
    }
    attempt
        .sources
        .iter()
        .find(|(id, _)| id == selection.source_id)
        .map(|(_, source)| source)
        .ok_or_else(expired)
}

fn opaque_id() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}
fn expired() -> CommandError {
    CommandError::Authorization("Device enrollment expired; start again".into())
}
fn signed_out(app: &AppState, generation: u64) -> Result<(), CommandError> {
    app.session()
        .without_session(generation, || ())
        .map_err(CommandError::Authorization)
}

#[tauri::command]
pub async fn begin_device_enrollment(
    app_state: tauri::State<'_, AppState>,
) -> Result<EnrollmentStarted, CommandError> {
    let _auth = app_state.auth_operation.lock().await;
    let generation = app_state.session().generation();
    signed_out(&app_state, generation)?;
    let id = opaque_id();
    *app_state.enrollment.1.lock().map_err(|_| expired())? = None;
    *app_state.enrollment.0.lock().map_err(|_| expired())? = Some(Attempt {
        id: id.clone(),
        generation,
        device: Arc::new(DeviceEnrollment::new(DeviceIdentity::generate())),
        probe_revision: 0,
        logins: BTreeMap::new(),
        sources: Vec::new(),
        publishing: false,
    });
    Ok(EnrollmentStarted { id })
}

#[tauri::command]
pub async fn probe_device_enrollment(
    app_state: tauri::State<'_, AppState>,
    enrollment_id: String,
    targets: Vec<String>,
) -> Result<Vec<EnrollmentSourceInfo>, CommandError> {
    let (device, generation, revision) = {
        let mut state = app_state.enrollment.0.lock().map_err(|_| expired())?;
        let attempt = state
            .as_mut()
            .filter(|a| a.id == enrollment_id && !a.publishing)
            .ok_or_else(expired)?;
        let revision = attempt.start_probe();
        (attempt.device.clone(), attempt.generation, revision)
    };
    signed_out(&app_state, generation)?;
    if targets.len() > 64 {
        return Err(CommandError::Validation(
            "Too many discovery addresses".into(),
        ));
    }
    let targets: Vec<SocketAddr> = targets
        .iter()
        .map(|target| {
            target.parse().map_err(|_| {
                CommandError::Validation("Enter an IP address and discovery port".into())
            })
        })
        .collect::<Result<_, _>>()?;
    let sources = device
        .probe_sources(&targets, Duration::from_secs(3))
        .await?;
    let hints = local_logins(
        app_state.inner().clone(),
        sources.iter().map(EnrollmentSource::account_id).collect(),
    )
    .await?;
    signed_out(&app_state, generation)?;
    let mut state = app_state.enrollment.0.lock().map_err(|_| expired())?;
    let attempt = state
        .as_mut()
        .filter(|a| a.id == enrollment_id && a.probe_revision == revision && !a.publishing)
        .ok_or_else(expired)?;
    attempt.logins = hints.clone();
    attempt.sources = sources
        .into_iter()
        .map(|source| (opaque_id(), source))
        .collect();
    Ok(attempt
        .sources
        .iter()
        .map(|(id, source)| EnrollmentSourceInfo {
            id: id.clone(),
            device_id: source.public_identity().user_id(),
            account_id: source.account_id(),
            nickname: source.name().into(),
            addresses: vec![source.address().to_string()],
            local_login: hints
                .get(&source.account_id())
                .map(|name| LocalLoginHint { name: name.clone() }),
        })
        .collect())
}

#[tauri::command]
pub fn cancel_device_enrollment(
    app_state: tauri::State<'_, AppState>,
    enrollment_id: String,
) -> Result<bool, CommandError> {
    cancel_attempt(&app_state.enrollment, &enrollment_id)
}

// A missing ticket can mean that publication already won. Only removing this
// exact attempt proves a delayed transfer can no longer publish here. Do not
// block the UI thread on a filesystem commit holding the enrollment lock.
fn cancel_attempt(enrollment: &EnrollmentState, id: &str) -> Result<bool, CommandError> {
    let mut state = enrollment
        .0
        .try_lock()
        .map_err(|_| CommandError::Validation("Device enrollment is busy".into()))?;
    if state.as_ref().is_some_and(|a| a.id == id && !a.publishing) {
        *state = None;
        return Ok(true);
    }
    // A factor challenge may follow publication. Discard its credential,
    // but never claim the profile itself was withdrawn.
    let mut proof = enrollment.1.try_lock().map_err(|_| expired())?;
    if proof.as_ref().is_some_and(|v| v.id == id) {
        *proof = None;
    }
    Ok(false)
}

// Installed atomically with the new profile, independently of the secret
// factor challenge. Its presence is only a reminder, never admission proof.
const REGISTRATION_NOTICE: &str = "device-registration-pending.json";

fn registration_notice(directory: &Path, dismiss: bool) -> Result<bool, CommandError> {
    let path = directory.join(REGISTRATION_NOTICE);
    if dismiss {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(CommandError::Io(
                "Could not clear registration notice".into(),
            )),
        }
    } else {
        path.try_exists()
            .map_err(|_| CommandError::Io("Could not check registration notice".into()))
    }
}

/// A cold sign-in and a WebView reload must notice a lost receipt even
/// after cancellation, expiry or restart discarded the one-time credential.
#[tauri::command]
pub async fn enrollment_registration_notice(
    app_state: tauri::State<'_, AppState>,
    node_state: tauri::State<'_, NodeState>,
    owner: String,
    dismiss: bool,
) -> Result<bool, CommandError> {
    let app = app_state.inner().clone();
    let lease = app
        .session()
        .capture()
        .map_err(CommandError::Authorization)?;
    let revision = app.app_lock().authorization_revision()?;
    let root = crate::recovery::data_root(&node_state);
    let auth = app.auth_operation.clone().lock_owned().await;
    let lifecycle = node_state.lock_profile_lifecycle().await;
    tokio::task::spawn_blocking(move || {
        let _guards = (auth, lifecycle);
        app.session()
            .matching(&lease, |info| {
                if info.user.user_id != owner {
                    return Err(expired());
                }
                app.app_lock().with_unchanged_revision(revision, || {
                    registration_notice(&root.join("accounts").join(&info.user.user_id), dismiss)
                })
            })
            .map_err(CommandError::Authorization)?
    })
    .await
    .map_err(|_| CommandError::Service("Registration worker stopped".into()))?
}

/// No live users/accounts directory exists until all source proof and staged
/// credentials have been verified. Caller holds lifecycle and auth authority.
fn stage_enrolled(
    root: &Path,
    enrolled: &EnrolledDevice,
    publish: impl FnOnce(&Path, &str, &str) -> Result<(), CommandError>,
) -> Result<crate::shared_account_login::AccountLogin, CommandError> {
    let mut credentials =
        crate::shared_account_login::AccountLogin::decode(enrolled.access_snapshot())?;
    let profile = enrolled.profile().ok_or_else(|| {
        CommandError::LinkUpgradeRequired(
            "Update the source device to transfer its verified profile".into(),
        )
    })?;
    let identity_password = Zeroizing::new(opaque_id());
    let node_password = Zeroizing::new(opaque_id());
    std::fs::create_dir_all(root)
        .map_err(|_| CommandError::Io("Could not create device storage".into()))?;
    let stage = tempfile::Builder::new()
        .prefix("recovery-stage-")
        .tempdir_in(root)
        .map_err(|_| CommandError::Io("Could not stage linked device".into()))?;
    let manager = IdentityManager::new(FileManager::new(stage.path().to_path_buf()));
    let user = manager
        .register_user(&credentials.login_name, &identity_password)
        .map_err(|_| CommandError::Auth("Could not prepare linked sign-in".into()))?;
    manager
        .set_display_name(
            &credentials.login_name,
            &identity_password,
            &profile.display_name,
        )
        .map_err(|_| CommandError::Auth("Invalid source nickname".into()))?;
    let directory = stage.path().join("accounts").join(&user.user_id);
    std::fs::create_dir_all(&directory)
        .map_err(|_| CommandError::Io("Could not stage linked account".into()))?;
    enrolled.persist_profile(&directory, &node_password)?;
    manager
        .install_account_login(
            &credentials.login_name,
            &identity_password,
            &node_password,
            &enrolled.account_id(),
            &credentials.login_name,
            &credentials.password,
        )
        .map_err(|_| CommandError::Auth("Could not prepare shared sign-in".into()))?;
    let verified = manager
        .authenticate_account_login(&credentials.login_name, &credentials.password)
        .map_err(|_| CommandError::Auth("Shared sign-in verification failed".into()))?;
    if verified.user.user_id != user.user_id {
        return Err(expired());
    }
    let reopened = Node::open_recovery_profile(&directory, &node_password)
        .map_err(|_| CommandError::Crypto("Linked account verification failed".into()))?;
    if reopened.account_id() != enrolled.account_id() {
        return Err(expired());
    }
    if credentials.sync_all {
        for category in [
            SyncCategory::Attachments,
            SyncCategory::Profile,
            SyncCategory::Appearance,
            SyncCategory::Contacts,
        ] {
            reopened.set_device_sync_category(category, true)?;
        }
    }
    if let Some(policy) = credentials.security.take()
        && policy.generation > 0
    {
        manager
            .import_account_security(
                &credentials.login_name,
                &identity_password,
                0,
                policy.into_state(),
            )
            .map_err(|_| CommandError::Auth("Could not install account security policy".into()))?;
    }
    crate::shared_account_login::stage_applied_login(&directory, enrolled.access_snapshot())?;
    reopened
        .close_profile()
        .map_err(|_| CommandError::Crypto("Linked profile still has active storage work".into()))?;
    crate::config_store::write_account(&directory.join(REGISTRATION_NOTICE), &true)?;
    publish(stage.path(), &credentials.login_name, &user.user_id)?;
    Ok(credentials)
}

fn publish_verified(
    root: &Path,
    app: &AppState,
    selection: Selection<'_>,
    stage: &Path,
    username: &str,
    owner: &str,
) -> Result<(), CommandError> {
    let mut state = app.enrollment.0.lock().map_err(|_| expired())?;
    let attempt = state.as_mut().ok_or_else(expired)?;
    let account_id = selected_source(attempt, selection)?.account_id();
    let generation = selection.generation;
    signed_out(app, generation)?;
    attempt.publishing = true;
    let result = app
        .auth_service()
        .identity_manager()
        .publish_enrolled_account_login(&account_id, username, || {
            app.session()
                .without_session(generation, || {
                    crate::recovery::publish_staged_profile(root, stage, username, owner)
                })
                .map_err(CommandError::Authorization)?
        });
    let result = match result {
        Ok(Some(result)) => result,
        Ok(None) => Err(already_local()),
        Err(IdentityError::UserAlreadyExists(_)) => Err(CommandError::LinkLoginConflict(
            "This login name is already in use on this computer. No local account was replaced."
                .into(),
        )),
        Err(_) => Err(CommandError::Io(
            "Could not verify local login availability".into(),
        )),
    };
    if result.is_err() {
        attempt.publishing = false;
    } else {
        // Publication is final even when sign-in needs another factor. Never
        // let a second submission reuse this device identity or staging ticket.
        *state = None;
    }
    result
}

fn retire_return(
    app: &AppState,
    selection: Selection<'_>,
    account: &str,
    alias: &str,
) -> Result<(), CommandError> {
    let mut state = app.enrollment.0.lock().map_err(|_| expired())?;
    let attempt = state.as_ref().ok_or_else(expired)?;
    if selected_source(attempt, selection)?.account_id() != account
        || attempt.logins.get(account).and_then(|hint| hint.as_deref()) != Some(alias)
    {
        return Err(expired());
    }
    signed_out(app, selection.generation)?;
    *state = None;
    Ok(())
}

fn sign_in_required() -> CommandError {
    CommandError::LinkSignInRequired(
        "Account saved. Return to sign-in and use the account from the other computer.".into(),
    )
}

enum Authorized {
    Existing(String, mesh_talk_core::node::AccountAccessSnapshot),
    New(
        Box<EnrolledDevice>,
        Box<mesh_talk_core::node::EnrollmentReceipt>,
    ),
    Verify,
}

fn activate_authorized(
    app: &AppState,
    root: &Path,
    mut pending: Verification,
    proof: Option<String>,
) -> Result<
    (
        crate::services::user::User,
        String,
        crate::desktop_session::SessionLease,
        AccountLogin,
    ),
    CommandError,
> {
    signed_out(app, pending.generation)?;
    if std::time::Instant::now() >= pending.deadline {
        return Err(expired());
    }
    let credentials = &mut pending.credentials;
    match app.auth_service().login_paired_session(
        root,
        &pending.account,
        &credentials.login_name,
        credentials.password.clone(),
        proof,
        credentials.security.take(),
    ) {
        Ok((user, token, lease)) => Ok((user, token, lease, pending.credentials)),
        Err(AuthError::InvalidInput(reason)) if reason == "TOTP_REQUIRED" => {
            app.enrollment.await_verification(pending)?;
            Err(CommandError::LinkVerificationRequired(reason))
        }
        Err(AuthError::InvalidInput(reason)) if reason == "TOTP_INVALID" => {
            pending.remaining -= 1;
            if pending.remaining == 0 || std::time::Instant::now() >= pending.deadline {
                return Err(expired());
            }
            app.enrollment.await_verification(pending)?;
            Err(CommandError::LinkVerificationInvalid(reason))
        }
        Err(_) => Err(CommandError::LinkLoginChanged(
            "Could not verify the existing local login.".into(),
        )),
    }
}

#[tauri::command]
pub async fn complete_device_enrollment<R: tauri::Runtime>(
    app_handle: tauri::AppHandle<R>,
    app_state: tauri::State<'_, AppState>,
    node_state: tauri::State<'_, NodeState>,
    settings_state: tauri::State<'_, crate::settings::SettingsState>,
    enrollment_id: String,
    source_id: String,
    code: String,
    include_history: bool,
    totp: Option<String>,
) -> Result<LoginResult, CommandError> {
    let code = Zeroizing::new(code);
    let (generation, authorized) = if totp.is_some() {
        if !code.is_empty() {
            return Err(expired());
        }
        (app_state.session().generation(), Authorized::Verify)
    } else {
        let (device, source, generation) = {
            let state = app_state.enrollment.0.lock().map_err(|_| expired())?;
            let attempt = state
                .as_ref()
                .filter(|a| a.id == enrollment_id && !a.publishing)
                .ok_or_else(expired)?;
            let source = attempt
                .sources
                .iter()
                .find(|(id, _)| id == &source_id)
                .ok_or_else(expired)?
                .1
                .clone();
            (attempt.device.clone(), source, attempt.generation)
        };
        signed_out(&app_state, generation)?;
        // Discovery is a routing hint. The signed transfer and local keystore
        // still have to authenticate this exact account before session activation.
        let returning = enrollment_destination(
            &app_state,
            Selection {
                enrollment_id: &enrollment_id,
                source_id: &source_id,
                generation,
            },
            &source,
        )
        .await?;
        let approved = match returning {
            Some(alias) => {
                Authorized::Existing(alias, device.authorize_login(&source, &code).await?)
            }
            None => {
                let (enrolled, receipt) = device
                    .prepare_install(&source, &code, include_history)
                    .await?;
                Authorized::New(Box::new(enrolled), Box::new(receipt))
            }
        };
        (generation, approved)
    };
    drop(code);
    let auth = app_state.auth_operation.clone().lock_owned().await;
    let lifecycle = node_state.lock_profile_lifecycle().await;
    signed_out(&app_state, generation)?;
    let root = crate::recovery::data_root(&node_state);
    let app = app_state.inner().clone();
    let (published, receipt) = tokio::sync::oneshot::channel::<(
        Box<mesh_talk_core::node::EnrollmentReceipt>,
        std::path::PathBuf,
    )>();
    let worker = tokio::task::spawn_blocking(move || {
        let _auth = auth;
        let _lifecycle = lifecycle;
        let selection = Selection {
            enrollment_id: &enrollment_id,
            source_id: &source_id,
            generation,
        };
        let approved = |account, credentials| Verification {
            id: enrollment_id.clone(),
            source: source_id.clone(),
            generation,
            account,
            credentials,
            deadline: std::time::Instant::now() + Duration::from_secs(120),
            remaining: 5,
        };
        let pending = match authorized {
            Authorized::Verify => app
                .enrollment
                .take_verification(&enrollment_id, &source_id)?,
            Authorized::Existing(alias, snapshot) => {
                let account = snapshot.account_id();
                let mut credentials = AccountLogin::decode(&snapshot)?;
                retire_return(&app, selection, &account, &alias)?;
                credentials.login_name = alias;
                approved(account, credentials)
            }
            Authorized::New(enrolled, receipt) => {
                let credentials = stage_enrolled(&root, &enrolled, |stage, username, owner| {
                    publish_verified(&root, &app, selection, stage, username, owner)?;
                    let directory = root.join("accounts").join(owner);
                    let _ = published.send((receipt, directory));
                    Ok(())
                })?;
                approved(enrolled.account_id(), credentials)
            }
        };
        let (user, token, lease, credentials) = activate_authorized(&app, &root, pending, totp)?;
        let node_password = app
            .session()
            .matching(&lease, |info| info.node_storage_password.clone())
            .map_err(|_| sign_in_required())?;
        Ok::<_, CommandError>((user, token, lease, node_password, credentials))
    });
    // Network I/O owns no session or profile lock. An interrupted receipt
    // cannot roll back a verified local profile or replay the invitation.
    let (result, unconfirmed) = tokio::join!(worker, async {
        let Ok((receipt, directory)) = receipt.await else {
            return false;
        };
        if !receipt.published().await {
            return true;
        }
        let lifecycle = node_state.lock_profile_lifecycle().await;
        !matches!(
            tokio::task::spawn_blocking(move || {
                let _lifecycle = lifecycle;
                registration_notice(&directory, true)
            })
            .await,
            Ok(Ok(false))
        )
    });
    let (user, token, lease, node_password, credentials) =
        result.map_err(|_| CommandError::Internal("Device enrollment worker stopped".into()))??;
    settings_state
        .activate_session(&app_state, &lease)
        .await
        .map_err(|_| sign_in_required())?;
    let saved_session = crate::commands::remember_login_owned(
        app_handle.clone(),
        app_state.inner().clone(),
        settings_state.inner().clone(),
        lease.clone(),
        credentials.password.clone(),
    )
    .await
    .map_err(|_| sign_in_required())?;
    crate::runtime_bootstrap::spawn_node_runtime(
        app_handle,
        lease,
        node_password,
        node_state.inner().clone(),
        app_state.session().clone(),
    );
    Ok(LoginResult {
        registration_unconfirmed: unconfirmed.then_some(true),
        success: true,
        token: Some(token),
        user: Some(user.into()),
        saved_session: Some(saved_session),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_talk_core::node::NodeRuntime;

    #[test]
    fn cancellation_only_confirms_a_retired_unpublished_ticket() {
        let state = EnrollmentState::default();
        assert!(!cancel_attempt(&state, "gone").unwrap());
        let mut guard = state.0.lock().unwrap();
        *guard = Some(Attempt {
            id: "active".into(),
            generation: 1,
            device: Arc::new(DeviceEnrollment::new(DeviceIdentity::generate())),
            logins: BTreeMap::new(),
            sources: Vec::new(),
            probe_revision: 1,
            publishing: true,
        });
        assert!(cancel_attempt(&state, "active").is_err());
        drop(guard);
        assert!(!cancel_attempt(&state, "active").unwrap());
        state.0.lock().unwrap().as_mut().unwrap().publishing = false;
        assert!(!cancel_attempt(&state, "obsolete").unwrap());
        assert!(cancel_attempt(&state, "active").unwrap());
        assert!(!cancel_attempt(&state, "active").unwrap());
    }

    #[tokio::test]
    async fn verified_enrollment_publishes_shared_login_and_profile_without_temporary_account() {
        assert_verified_enrollment(true).await;
        assert_verified_enrollment(false).await;
    }

    async fn assert_verified_enrollment(include_history: bool) {
        let source_root = tempfile::tempdir().unwrap();
        let target_root = tempfile::tempdir().unwrap();
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        drop(socket);
        let runtime = NodeRuntime::start(
            source_root.path(),
            "00000000-0000-4000-8000-000000000001",
            "Source nickname",
            "source storage password",
            port,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        let source = runtime.handle();
        source.set_profile_display_name("Source nickname").unwrap();
        let password = "  shared raw password  ";
        let payload = serde_json::to_vec(&serde_json::json!({"version":1,"login_name":"Federer","password":password,"sync_all":true})).unwrap();
        source
            .publish_account_access_if(payload, |commit| commit())
            .unwrap();
        let announce = source.signed_announce("Source nickname", runtime.listen_tcp_port());
        let selected =
            EnrollmentSource::from_announce(announce, "127.0.0.1".parse().unwrap()).unwrap();
        let (unseen, replaced) = source.issue_computer_invitation();
        assert!(runtime.start_linking() == unseen);
        let (code, mut consumed) = source.issue_computer_invitation();
        assert!(code != unseen, "a retry must get a new two-minute lifetime");
        assert!(replaced.await.is_err());
        assert!(matches!(
            consumed.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        let enrollment = DeviceEnrollment::new(DeviceIdentity::generate());
        assert!(!target_root.path().join("users").exists());
        assert!(!target_root.path().join("accounts").exists());
        let pristine = source.linked_devices();
        let (abandoned, pending) = enrollment
            .prepare_install(&selected, &code, include_history)
            .await
            .unwrap();
        assert!(
            !source.withdraw_invitation(),
            "authorization won before cancellation"
        );
        consumed
            .try_recv()
            .expect("source consumed the code before local publication");
        assert!(
            !target_root.path().join("users").exists(),
            "network pairing cannot publish local users"
        );
        assert!(stage_enrolled(target_root.path(), &abandoned, |_, _, _| Err(expired())).is_err());
        drop((pending, abandoned));
        assert_eq!(source.linked_devices(), pristine);
        let (code, accepted) = source.issue_computer_invitation();
        let (enrolled, pending) = enrollment
            .prepare_install(&selected, &code, include_history)
            .await
            .unwrap();
        accepted.await.unwrap();
        assert_eq!(source.linked_devices(), pristine);
        assert!(
            !target_root.path().join("users").exists(),
            "cancelled enrollment must not reserve the login name"
        );
        assert_eq!(
            std::fs::read_dir(target_root.path()).unwrap().count(),
            0,
            "staged secrets removed after cancellation"
        );
        let manager = Arc::new(IdentityManager::new(FileManager::new(
            target_root.path().to_path_buf(),
        )));
        let app = AppState::new(crate::services::auth_service::AuthService::new(
            manager.clone(),
        ));
        let generation = app.session().generation();
        *app.enrollment.0.lock().unwrap() = Some(Attempt {
            id: "attempt".into(),
            generation,
            device: Arc::new(enrollment),
            probe_revision: 1,
            logins: BTreeMap::new(),
            sources: vec![("verified".into(), selected.clone())],
            publishing: false,
        });
        let selection = Selection {
            enrollment_id: "attempt",
            source_id: "verified",
            generation,
        };
        app.session().clear();
        assert!(
            stage_enrolled(target_root.path(), &enrolled, |stage, name, owner| {
                publish_verified(target_root.path(), &app, selection, stage, name, owner)
            })
            .is_err(),
            "a session transition during preparation must prevent publication"
        );
        assert!(!target_root.path().join("users").exists());
        let generation = app.session().generation();
        app.enrollment
            .0
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .generation = generation;
        assert!(
            stage_enrolled(target_root.path(), &enrolled, |stage, name, owner| {
                publish_verified(
                    target_root.path(),
                    &app,
                    Selection {
                        enrollment_id: "cancelled-attempt",
                        generation,
                        ..selection
                    },
                    stage,
                    name,
                    owner,
                )
            })
            .is_err(),
            "cancelled/replaced attempt cannot publish into the same signed-out session"
        );
        // A late, already verified transfer cannot publish during a rescan,
        // after a failed probe, or after reselecting the same physical device.
        let stale = Selection {
            generation,
            ..selection
        };
        let unused_stage = tempfile::tempdir_in(target_root.path()).unwrap();
        {
            let mut state = app.enrollment.0.lock().unwrap();
            let attempt = state.as_mut().unwrap();
            assert_eq!(attempt.start_probe(), 2);
            assert!(attempt.sources.is_empty());
        }
        let late_publish = || {
            publish_verified(
                target_root.path(),
                &app,
                stale,
                unused_stage.path(),
                "Federer",
                "unused",
            )
        };
        assert!(matches!(
            late_publish(),
            Err(CommandError::Authorization(_))
        ));
        {
            let mut state = app.enrollment.0.lock().unwrap();
            let attempt = state.as_mut().unwrap();
            assert_eq!(attempt.start_probe(), 3);
            attempt.sources.push(("fresh".into(), selected.clone()));
        }
        assert!(matches!(
            late_publish(),
            Err(CommandError::Authorization(_))
        ));
        assert!(!target_root.path().join("users").exists());
        stage_enrolled(target_root.path(), &enrolled, |stage, name, owner| {
            publish_verified(
                target_root.path(),
                &app,
                Selection {
                    source_id: "fresh",
                    generation,
                    ..selection
                },
                stage,
                name,
                owner,
            )
        })
        .unwrap();
        assert!(app.enrollment.0.lock().unwrap().is_none());
        assert_eq!(source.linked_devices(), pristine);
        assert!(pending.published().await);
        assert_eq!(source.linked_devices().len(), pristine.len() + 1);
        assert!(!cancel_attempt(&app.enrollment, "attempt").unwrap());
        *app.enrollment.0.lock().unwrap() = Some(Attempt {
            id: "new-attempt".into(),
            generation,
            device: Arc::new(DeviceEnrollment::new(DeviceIdentity::generate())),
            probe_revision: 1,
            logins: BTreeMap::new(),
            sources: vec![("verified".into(), selected.clone())],
            publishing: false,
        });
        let again = Selection {
            enrollment_id: "new-attempt",
            source_id: "verified",
            generation,
        };
        let hints = local_logins(app.clone(), vec![selected.account_id()])
            .await
            .unwrap();
        assert_eq!(hints[&selected.account_id()].as_deref(), Some("Federer"));
        let (_, mut unused) = source.issue_computer_invitation();
        assert!(matches!(
            enrollment_destination(&app, again, &selected).await,
            Err(CommandError::LinkAlreadyLocal(_))
        ));
        assert!(matches!(
            unused.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        assert!(
            source.withdraw_invitation(),
            "the source code was never spent"
        );
        let late_match = publish_verified(
            target_root.path(),
            &app,
            again,
            unused_stage.path(),
            "DifferentAlias",
            "unused",
        )
        .unwrap_err();
        assert_eq!(
            serde_json::to_value(late_match).unwrap()["kind"],
            "link-already-local"
        );
        assert!(app.session().without_session(generation, || ()).is_ok());
        assert!(!target_root.path().join("users/DifferentAlias").exists());
        let other = mesh_talk_core::discovery::Announce::new_with_account(
            &DeviceIdentity::generate(),
            &mesh_talk_core::identity::account::Account::generate(),
            "Source nickname",
            port,
        );
        let other_source =
            EnrollmentSource::from_announce(other, "127.0.0.1".parse().unwrap()).unwrap();
        app.enrollment.0.lock().unwrap().as_mut().unwrap().sources =
            vec![("other".into(), other_source.clone())];
        assert!(matches!(
            enrollment_destination(&app, again, &selected).await,
            Err(CommandError::Authorization(_))
        ));
        let different = Selection {
            source_id: "other",
            ..again
        };
        enrollment_destination(&app, different, &other_source)
            .await
            .unwrap();
        let conflict = publish_verified(
            target_root.path(),
            &app,
            different,
            unused_stage.path(),
            "Federer",
            "unused",
        )
        .unwrap_err();
        assert_eq!(
            serde_json::to_value(conflict).unwrap()["kind"],
            "link-login-conflict"
        );
        assert_eq!(
            serde_json::to_value(sign_in_required()).unwrap()["kind"],
            "link-sign-in-required"
        );
        let resolved = manager
            .authenticate_account_login("Federer", password)
            .unwrap();
        assert_eq!(resolved.user.effective_display_name(), "Source nickname");
        assert_ne!(resolved.identity_password, password);
        assert_ne!(resolved.node_storage_password, password);
        assert!(
            manager
                .authenticate_account_login("Federer", password.trim())
                .is_err()
        );
        let directory = target_root
            .path()
            .join("accounts")
            .join(&resolved.user.user_id);
        let reopened =
            Node::open_recovery_profile(&directory, &resolved.node_storage_password).unwrap();
        assert_eq!(reopened.account_id(), source.account_id());
        assert_eq!(
            reopened.user_id(),
            enrolled.device_public_identity().user_id()
        );
        assert_ne!(reopened.user_id(), source.user_id());
        let policy = reopened.device_sync_policy();
        assert_eq!(
            policy.history, include_history,
            "explicit history consent survives source full-sync defaults"
        );
        assert!(policy.attachments && policy.profile && policy.contacts && policy.appearance);
        let applied: serde_json::Value = serde_json::from_slice(
            &std::fs::read(directory.join("account-login-applied.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(applied["revision"], enrolled.access_snapshot().revision());
        assert_eq!(applied["account_id"], enrolled.account_id());
        assert_eq!(
            reopened
                .account_profile(&source.account_id())
                .unwrap()
                .unwrap()
                .display_name,
            "Source nickname"
        );
        assert!(
            manager
                .publish_new_account_login("Federer", || panic!("must not overwrite existing user"))
                .is_err()
        );
        // A new approval unlocks the existing profile. A displayed name, a
        // reused alias, a stale ticket or a password alone cannot switch it.
        let account = selected.account_id();
        let before = std::fs::read(directory.join("identity.keystore")).unwrap();
        {
            let mut state = app.enrollment.0.lock().unwrap();
            let attempt = state.as_mut().unwrap();
            attempt.sources = vec![("verified".into(), selected.clone())];
            attempt.logins = hints;
        }
        assert_eq!(
            enrollment_destination(&app, again, &selected)
                .await
                .unwrap()
                .as_deref(),
            Some("Federer")
        );
        assert!(retire_return(&app, different, &account, "Federer").is_err());
        assert!(retire_return(&app, again, &account, "another").is_err());
        let (code, accepted) = source.issue_computer_invitation();
        let before_source = source.linked_devices();
        let before_target = reopened.linked_devices();
        let temporary = DeviceEnrollment::new(DeviceIdentity::generate());
        let transfer = temporary.authorize_login(&selected, &code).await.unwrap();
        accepted.await.unwrap();
        assert!(temporary.authorize_login(&selected, &code).await.is_err());
        for _ in 0..2 {
            let (fresh, receipt) = source.issue_computer_invitation();
            let other = DeviceEnrollment::new(DeviceIdentity::generate());
            let approval = other.authorize_login(&selected, &fresh).await.unwrap();
            receipt.await.unwrap();
            assert_eq!(approval, transfer);
            assert_eq!(source.linked_devices(), before_source);
            assert_eq!(reopened.linked_devices(), before_target);
        }
        let access = AccountLogin::decode(&transfer).unwrap();
        assert!(
            app.auth_service()
                .login_paired_session(
                    target_root.path(),
                    &other_source.account_id(),
                    "Federer",
                    access.password.clone(),
                    None,
                    None
                )
                .is_err()
        );
        assert!(
            app.auth_service()
                .login_paired_session(
                    target_root.path(),
                    &account,
                    "Federer",
                    "stale".into(),
                    None,
                    None
                )
                .is_err()
        );
        assert!(app.session().without_session(generation, || ()).is_ok());
        retire_return(&app, again, &account, "Federer").unwrap();
        assert!(retire_return(&app, again, &account, "Federer").is_err());
        let mut ready = Verification {
            id: "challenge".into(),
            source: "source".into(),
            generation,
            account,
            credentials: access,
            remaining: 5,
            deadline: std::time::Instant::now() + Duration::from_secs(120),
        };
        let (user, _, lease, _) = if include_history {
            use mesh_talk_core::identity::account_security::{AccountSecurity, TotpEnrollment};
            use sha2::{Digest, Sha256};
            let recovery = "fixture-once";
            // The old offline profile has no factor yet. A signed incoming
            // policy must be active before a paired session can open.
            ready.credentials.security = Some(
                AccountSecurity {
                    version: 1,
                    generation: 1,
                    totp: Some(TotpEnrollment {
                        secret: [2; 20],
                        recovery_hashes: vec![Sha256::digest(recovery.as_bytes()).into()],
                    }),
                    ..Default::default()
                }
                .into_policy(),
            );
            assert!(matches!(
                activate_authorized(&app, target_root.path(), ready, None),
                Err(CommandError::LinkVerificationRequired(_))
            ));
            assert!(app.enrollment.take_verification("other", "source").is_err());
            let proof = || {
                app.enrollment
                    .take_verification("challenge", "source")
                    .unwrap()
            };
            assert!(matches!(
                activate_authorized(&app, target_root.path(), proof(), Some("wrong".into())),
                Err(CommandError::LinkVerificationInvalid(_))
            ));
            assert!(app.session().without_session(generation, || ()).is_ok());
            let activated =
                activate_authorized(&app, target_root.path(), proof(), Some(recovery.into()))
                    .unwrap();
            assert!(
                app.enrollment
                    .take_verification("challenge", "source")
                    .is_err()
            );
            activated
        } else {
            activate_authorized(&app, target_root.path(), ready, None).unwrap()
        };
        assert_eq!(user.user_id, resolved.user.user_id);
        assert_eq!(
            app.session()
                .matching(&lease, |info| info.node_storage_password
                    == resolved.node_storage_password),
            Ok(true)
        );
        assert_eq!(
            std::fs::read(directory.join("identity.keystore")).unwrap(),
            before
        );
        assert_eq!(
            std::fs::read_dir(target_root.path().join("accounts"))
                .unwrap()
                .count(),
            1
        );
        assert_eq!(reopened.device_sync_policy().history, include_history);
        assert_eq!(source.linked_devices(), before_source);
        assert_eq!(reopened.linked_devices(), before_target);
        reopened.close_profile().unwrap();
        // Simulate a missed source acknowledgement across a factor challenge
        // and profile reopen. Dismissal belongs only to this local owner.
        assert!(registration_notice(&directory, false).unwrap());
        assert!(
            !registration_notice(&target_root.path().join("accounts").join("other"), false)
                .unwrap()
        );
        assert!(!registration_notice(&directory, true).unwrap());
        assert!(!registration_notice(&directory, false).unwrap());
        let checked =
            Node::open_recovery_profile(&directory, &resolved.node_storage_password).unwrap();
        assert_eq!(checked.linked_devices(), before_target);
        assert_eq!(
            checked.user_id(),
            enrolled.device_public_identity().user_id()
        );
        assert_eq!(checked.device_sync_policy().history, include_history);
        checked.close_profile().unwrap();
        drop(source);
        runtime.stop().await;
        let source_directory = source_root
            .path()
            .join("accounts")
            .join("00000000-0000-4000-8000-000000000001");
        let checked =
            Node::open_recovery_profile(&source_directory, "source storage password").unwrap();
        assert_eq!(checked.linked_devices(), before_source);
        checked.close_profile().unwrap();
    }
}
