//! Tauri authentication IPC commands and session lifecycle.
//! All messaging/contact/file/channel commands live in [`crate::chat_commands`].

#[cfg(test)]
use crate::chat_commands::RuntimeAuthority;
#[cfg(test)]
use crate::runtime_bootstrap::node_start_error_for_log;
use crate::runtime_bootstrap::spawn_node_runtime;
use crate::services::auth_service::AuthError;
use crate::services::user::User;
use crate::state::AppState;

/// An IPC command error, serialized to the frontend as a tagged `{ kind, message }` object
/// so the UI can branch on the kind (e.g. route an `auth` failure to the login screen, or
/// label a failed message with a meaningful cause) instead of string-matching.
///
/// The `kind` is a stable, granular taxonomy that mirrors what the core can actually
/// distinguish — we only split a failure into a finer kind when the core error variants
/// genuinely tell us the cause; otherwise it stays `internal`. The serialized `kind`
/// strings (hyphenated where the frontend expects it) are:
/// - `peer-unknown`     — recipient/peer not yet discovered / not in roster
/// - `relay-unreachable`— sync transport / post-office / network couldn't carry the op
/// - `crypto`           — seal / ratchet / decrypt / at-rest crypto failure
/// - `auth`             — login / keystore / session authentication
/// - `authorization`    — permission denied
/// - `io`               — file / disk / log I/O failure
/// - `not-started`      — the node runtime isn't running yet
/// - `invalid-input`    — caller-supplied input was rejected
/// - `link-*`           — the core's explicit device-pairing stage/recovery cause
/// - `internal`         — anything not distinguishable as one of the above
#[derive(Debug, serde::Serialize)]
#[serde(tag = "kind", content = "message")]
pub enum CommandError {
    #[serde(rename = "link-no-direct-route")]
    LinkNoDirectRoute(String),
    #[serde(rename = "link-connection")]
    LinkConnection(String),
    #[serde(rename = "link-timeout")]
    LinkTimeout(String),
    #[serde(rename = "link-rejected")]
    LinkRejected(String),
    #[serde(rename = "link-upgrade-required")]
    LinkUpgradeRequired(String),
    #[serde(rename = "link-protocol")]
    LinkProtocol(String),
    #[serde(rename = "peer-unknown")]
    PeerUnknown(String),
    #[serde(rename = "relay-unreachable")]
    RelayUnreachable(String),
    #[serde(rename = "crypto")]
    Crypto(String),
    #[serde(rename = "auth")]
    Auth(String),
    #[serde(rename = "totp-already-enabled")]
    TotpAlreadyEnabled(String),
    #[serde(rename = "enrollment-expired")]
    EnrollmentExpired(String),
    #[serde(rename = "invalid-enrollment-code")]
    InvalidEnrollmentCode(String),
    #[serde(rename = "authentication-required")]
    AuthenticationRequired(String),
    #[serde(rename = "authorization")]
    Authorization(String),
    #[serde(rename = "storage-full")]
    StorageFull(String),
    #[serde(rename = "io")]
    Io(String),
    #[serde(rename = "not-started")]
    NotStarted(String),
    #[serde(rename = "invalid-input")]
    InvalidInput(String),
    #[serde(rename = "history-pending")]
    HistoryPending(String),
    #[serde(rename = "internal")]
    Internal(String),
}

impl CommandError {
    /// The node runtime isn't running yet (no session / pre-login).
    pub fn not_started() -> Self {
        CommandError::NotStarted("node not started".into())
    }

    /// Construct a caller-input rejection. Named `Validation` historically; kept as a
    /// thin constructor so the many call sites read unchanged.
    #[allow(non_snake_case)]
    pub fn Validation(msg: String) -> Self {
        CommandError::InvalidInput(msg)
    }

    /// Construct an authentication failure (login/keystore/session).
    #[allow(non_snake_case)]
    pub fn Authentication(msg: String) -> Self {
        CommandError::Auth(msg)
    }

    /// Construct an operational/internal failure. Named `Service` historically.
    #[allow(non_snake_case)]
    pub fn Service(msg: String) -> Self {
        CommandError::Internal(msg)
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommandError::PeerUnknown(msg)
            | CommandError::LinkNoDirectRoute(msg)
            | CommandError::LinkConnection(msg)
            | CommandError::LinkTimeout(msg)
            | CommandError::LinkRejected(msg)
            | CommandError::LinkUpgradeRequired(msg)
            | CommandError::LinkProtocol(msg)
            | CommandError::RelayUnreachable(msg)
            | CommandError::Crypto(msg)
            | CommandError::TotpAlreadyEnabled(msg)
            | CommandError::EnrollmentExpired(msg)
            | CommandError::InvalidEnrollmentCode(msg)
            | CommandError::Auth(msg)
            | CommandError::AuthenticationRequired(msg)
            | CommandError::Authorization(msg)
            | CommandError::StorageFull(msg)
            | CommandError::Io(msg)
            | CommandError::NotStarted(msg)
            | CommandError::InvalidInput(msg)
            | CommandError::HistoryPending(msg)
            | CommandError::Internal(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for CommandError {}

/// A bare string error is an operational/internal failure by default.
impl From<String> for CommandError {
    fn from(msg: String) -> Self {
        CommandError::Internal(msg)
    }
}

impl From<mesh_talk_core::eventlog::LogError> for CommandError {
    fn from(error: mesh_talk_core::eventlog::LogError) -> Self {
        mesh_talk_core::node::NodeError::Log(error).into()
    }
}

/// Map a node operation failure to the finest kind the core can actually distinguish.
/// Sends, file ops, channel ops and pairing all surface as `NodeError`, so this is the
/// single place that drives the user-visible failure reason for those paths.
impl From<mesh_talk_core::node::NodeError> for CommandError {
    fn from(e: mesh_talk_core::node::NodeError) -> Self {
        use mesh_talk_core::dm::DmError;
        use mesh_talk_core::eventlog::LogError;
        use mesh_talk_core::node::NodeError;

        let msg = e.to_string();
        match e {
            NodeError::Linking(error) => {
                use mesh_talk_core::node::LinkingError;
                match error {
                    LinkingError::NoDirectRoute => CommandError::LinkNoDirectRoute(msg),
                    LinkingError::Connection(_) => CommandError::LinkConnection(msg),
                    LinkingError::ResponseTimeout => CommandError::LinkTimeout(msg),
                    LinkingError::Closed => CommandError::LinkRejected(msg),
                    LinkingError::UpgradeRequired => CommandError::LinkUpgradeRequired(msg),
                    LinkingError::InvalidResponse | LinkingError::Protocol(_) => {
                        CommandError::LinkProtocol(msg)
                    }
                }
            }
            NodeError::InvalidInput(_) | NodeError::RequestConflict => {
                CommandError::InvalidInput(msg)
            }
            NodeError::Authorization(_) => CommandError::Authorization(msg),
            // Recipient not yet discovered / not in the roster.
            NodeError::UnknownPeer(_) => CommandError::PeerUnknown(msg),

            // Sealing/opening the payload failed → crypto (Encrypt/Decrypt); a malformed
            // envelope is an internal serialization bug, not a user-visible crypto cause.
            NodeError::Seal(DmError::Encrypt) | NodeError::Seal(DmError::Decrypt) => {
                CommandError::Crypto(msg)
            }
            NodeError::Seal(DmError::Serialization(_)) => CommandError::Internal(msg),

            // The networked sync session failed. SessionError is crate-private in core, so
            // we can't split its variants here — but a sync session is fundamentally a
            // network op, so a failure is overwhelmingly "couldn't reach the relay/peer".
            NodeError::Session(_) | NodeError::CallRouteUnavailable => {
                CommandError::RelayUnreachable(msg)
            }

            // Appending the event locally failed: I/O vs at-rest crypto vs everything else.
            NodeError::Log(LogError::Io(error))
                if error.kind() == std::io::ErrorKind::StorageFull =>
            {
                CommandError::StorageFull(msg)
            }
            NodeError::Log(LogError::Io(_)) | NodeError::Log(LogError::CorruptFile(_)) => {
                CommandError::Io(msg)
            }
            NodeError::Log(LogError::Storage(_))
            | NodeError::Log(LogError::CorruptId)
            | NodeError::Log(LogError::BadSignature) => CommandError::Crypto(msg),
            NodeError::Log(_) => CommandError::Internal(msg),

            // Channel/File carry only a string from the core; we can't reliably split them
            // further, so they stay internal rather than fabricating a distinction.
            NodeError::Channel(_) | NodeError::File(_) => CommandError::Internal(msg),
        }
    }
}

pub type CommandResult<T> = Result<T, CommandError>;

#[derive(Clone, serde::Serialize)]
pub struct UserInfo {
    pub id: String,
    /// The shared account login name, or the legacy local login name.
    pub username: String,
    /// The editable, peer-facing display name (nickname). Equals `username` until changed.
    pub display_name: String,
}

impl From<User> for UserInfo {
    fn from(user: User) -> Self {
        let username = user.login_name().to_owned();
        Self {
            id: user.user_id,
            username,
            display_name: user.display_name,
        }
    }
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedSessionStatus {
    Saved,
    Failed,
    Disabled,
}

#[derive(serde::Serialize)]
pub struct LoginResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_session: Option<SavedSessionStatus>,
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<UserInfo>,
}

#[derive(serde::Serialize)]
pub struct LogoutResult {
    pub success: bool,
}

#[derive(serde::Serialize)]
pub struct RegisterResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<UserInfo>,
}

// ---------------------------------------------------------------------------
// Auth commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn login<R: tauri::Runtime>(
    app_handle: tauri::AppHandle<R>,
    username: String,
    password: String,
    totp: Option<String>,
    app_state: tauri::State<'_, AppState>,
    node_state: tauri::State<'_, crate::chat_commands::NodeState>,
    settings_state: tauri::State<'_, crate::settings::SettingsState>,
) -> Result<LoginResult, CommandError> {
    let clock = crate::logger::work_trace_enabled().then(std::time::Instant::now);
    let outcome =
        login_impl_with_totp(username, password.clone(), totp, app_state.inner(), None).await?;
    if let Some(clock) = clock {
        log::info!(
            target: crate::logger::STARTUP_LOG_TARGET,
            "desktop_login_auth_ms={}", clock.elapsed().as_millis()
        );
    }
    let mut result = outcome.result;

    if result.success {
        settings_state
            .activate_session(&app_state, &outcome.lease)
            .await?;
        let (node_password, login_password) = app_state
            .session()
            .matching(&outcome.lease, |info| {
                (
                    info.node_storage_password.clone(),
                    info.account_login_password.clone(),
                )
            })
            .map_err(CommandError::Authorization)?;
        {
            let saved_session_clock =
                crate::logger::work_trace_enabled().then(std::time::Instant::now);
            result.saved_session = Some(
                remember_login_owned(
                    app_handle.clone(),
                    app_state.inner().clone(),
                    settings_state.inner().clone(),
                    outcome.lease.clone(),
                    login_password,
                )
                .await?,
            );
            if let Some(clock) = saved_session_clock {
                log::info!(
                    target: crate::logger::STARTUP_LOG_TARGET,
                    "desktop_login_saved_session_ms={}", clock.elapsed().as_millis()
                );
            }
            spawn_node_runtime(
                app_handle.clone(),
                outcome.lease,
                node_password,
                node_state.inner().clone(),
                app_state.session().clone(),
            );
        }
    }

    Ok(result)
}

/// Restore an unlocked live desktop session without reauthentication or runtime replacement.
/// With no live session, "Stay signed in": if a username + keychain secret exist, run the
/// SAME path as [`login`] (verify the auth keystore + spawn the node) using the stored
/// credential, returning the `User` so the frontend can skip the login screen. Returns
/// `Ok(None)` (NOT an error) whenever there's nothing to resume — no saved session, or the
/// stored secret is stale — so the frontend falls back to manual login. A stale secret is
/// cleared so it can't keep failing on every launch.
#[tauri::command]
pub async fn auto_login<R: tauri::Runtime>(
    show_saved_login: Option<bool>,
    totp: Option<String>,
    app_handle: tauri::AppHandle<R>,
    app_state: tauri::State<'_, AppState>,
    node_state: tauri::State<'_, crate::chat_commands::NodeState>,
    settings_state: tauri::State<'_, crate::settings::SettingsState>,
) -> Result<Option<UserInfo>, CommandError> {
    let entry_generation = app_state.session().generation();
    if let Ok(lease) = app_state.session().capture() {
        // A renderer refresh does not retire the native session. Return only its
        // public identity while retaining exact-session and unlocked authority;
        // saved-login consent applies to cold startup, not this live session.
        return app_state
            .session()
            .matching(&lease, |info| {
                let revision = app_state.app_lock().authorization_revision()?;
                app_state.app_lock().with_unchanged_revision(revision, || {
                    Ok(Some(UserInfo::from(info.user.clone())))
                })
            })
            .map_err(CommandError::Authorization)?;
    }
    let settings = settings_state.get();
    if !settings.stay_signed_in {
        return Ok(None);
    }
    let Some(username) = settings.last_user else {
        return Ok(None);
    };
    let retry_or_manual = || {
        if show_saved_login == Some(true) {
            Err(CommandError::Authentication(
                "SAVED_LOGIN_UNAVAILABLE".into(),
            ))
        } else {
            Ok(None)
        }
    };
    #[cfg(any(test, target_os = "macos"))]
    if settings.startup_verification {
        // Startup verification is explicit and independent of Keychain ACL prompts.
        // Cancel means manual sign-in; do not erase a valid remembered credential.
        if crate::app_lock::authenticate_startup(&app_state)
            .await
            .is_err()
        {
            return retry_or_manual();
        }
    }
    #[cfg(test)]
    if let Some(entered) = app_state.owner_command_captured.lock().unwrap().as_ref() {
        let _ = entered.send("auto-login-entry");
    }
    // A legacy Keychain read can migrate (write) its item. It therefore shares
    // credential ordering with saves and clears, while retaining no session lock.
    let auth = app_state.auth_operation.clone().lock_owned().await;
    let session = app_state.session().clone();
    let current_settings = settings_state.inner().clone();
    let credential_user = username.clone();
    let saved = tokio::task::spawn_blocking(move || {
        let _auth = auth;
        let settings = current_settings.get();
        if session.unchanged(entry_generation, || ()).is_err()
            || !settings.stay_signed_in
            || settings.last_user.as_deref() != Some(credential_user.as_str())
        {
            return None;
        }
        crate::session_store::load_with_policy(&credential_user, settings.startup_verification)
    })
    .await
    .unwrap_or_else(|error| {
        log::warn!("saved-session credential read failed: {error}");
        None
    });
    let Some(password) = saved else {
        return retry_or_manual();
    };
    #[cfg(test)]
    {
        let gate = app_state.auto_admission_gate.lock().unwrap().take();
        if let Some((entered, release)) = gate {
            let _ = entered.send(());
            let _ = release.await;
        }
    }
    match login_impl_with_totp(
        username.clone(),
        password,
        totp,
        app_state.inner(),
        Some((entry_generation, settings_state.inner())),
    )
    .await
    {
        Ok(outcome) if outcome.result.success => {
            settings_state
                .activate_session(&app_state, &outcome.lease)
                .await?;
            let node_password = app_state
                .session()
                .matching(&outcome.lease, |info| info.node_storage_password.clone())
                .map_err(CommandError::Authorization)?;
            let user_info = UserInfo::from(outcome.user);
            spawn_node_runtime(
                app_handle.clone(),
                outcome.lease,
                node_password,
                node_state.inner().clone(),
                app_state.session().clone(),
            );
            Ok(Some(user_info))
        }
        Err(CommandError::InvalidInput(message))
            if matches!(message.as_str(), "TOTP_REQUIRED" | "TOTP_INVALID") =>
        {
            if show_saved_login == Some(true) {
                Err(CommandError::InvalidInput(message))
            } else {
                Ok(None)
            }
        }
        // Stored secret no longer authenticates (e.g. password changed elsewhere): forget it
        // and fall back to manual login rather than surfacing a hard error on every launch.
        Err(CommandError::Auth(message)) if message == "Invalid username or password" => {
            forget_saved_session_owned(
                app_handle,
                app_state.inner().clone(),
                settings_state.inner().clone(),
                entry_generation,
                Some(username),
                Some(settings.startup_verification),
            )
            .await?;
            Ok(None)
        }
        _ => retry_or_manual(),
    }
}

/// Explicit sign-out hook: forget the saved keychain secret + `last_user` so a subsequent
/// launch does NOT auto-login. Called by the frontend on "Sign out". Best-effort.
#[tauri::command]
pub async fn clear_saved_session<R: tauri::Runtime>(
    app_handle: tauri::AppHandle<R>,
    app_state: tauri::State<'_, AppState>,
    settings_state: tauri::State<'_, crate::settings::SettingsState>,
) -> Result<(), CommandError> {
    let generation = app_state.session().generation();
    let username = settings_state.get().last_user;
    #[cfg(test)]
    if let Some(entered) = app_state.owner_command_captured.lock().unwrap().as_ref() {
        let _ = entered.send("saved-clear-entry");
    }
    forget_saved_session_owned(
        app_handle,
        app_state.inner().clone(),
        settings_state.inner().clone(),
        generation,
        username,
        None,
    )
    .await
}

async fn forget_saved_session_owned<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    app: AppState,
    settings: crate::settings::SettingsState,
    generation: u64,
    username: Option<String>,
    startup_policy: Option<bool>,
) -> CommandResult<()> {
    let auth = app.auth_operation.clone().lock_owned().await;
    tokio::task::spawn_blocking(move || {
        let _auth = auth;
        let current = app
            .session()
            .unchanged(generation, || settings.get().last_user == username)
            .unwrap_or(false);
        if current {
            if let Some(username) = username {
                if startup_policy == Some(false) {
                    crate::settings::record_last_user(&handle, &settings, None);
                    crate::session_store::clear_with_policy(&username, false)
                        .map_err(CommandError::Io)?;
                } else {
                    forget_logged_out(&handle, &settings, &username);
                }
            } else {
                crate::settings::record_last_user(&handle, &settings, None);
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| CommandError::Service("Saved-login cleanup worker stopped".into()))?
}

/// After the caller commits a saved-login preference change, transfer its auth
/// guard into cleanup before any await. Cancelling the IPC waiter cannot let a
/// subsequent same-user credential write overtake this native clear.
pub(crate) fn spawn_saved_credential_cleanup(
    auth: tokio::sync::OwnedMutexGuard<()>,
    username: String,
) -> tokio::task::JoinHandle<()> {
    tokio::task::spawn_blocking(move || {
        let _auth = auth;
        crate::session_store::clear(&username);
    })
}

struct AuthOutcome {
    result: LoginResult,
    user: User,
    lease: crate::state::SessionLease,
}

fn remember_login<R: tauri::Runtime>(
    handle: &tauri::AppHandle<R>,
    app: &AppState,
    settings: &crate::settings::SettingsState,
    user: &User,
    lease: &crate::state::SessionLease,
    raw_password: &str,
) -> CommandResult<SavedSessionStatus> {
    persist_saved_login_checked(handle, settings, user, raw_password, |commit| {
        app.session()
            .matching(lease, |_| commit())
            .map_err(CommandError::Authentication)?
    })
}

/// Keep authentication serialization in the worker after IPC cancellation, but
/// never hold the session or app-lock mutex during an OS credential-store call.
pub(crate) async fn remember_login_owned<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    app: AppState,
    settings: crate::settings::SettingsState,
    lease: crate::state::SessionLease,
    raw_password: String,
) -> CommandResult<SavedSessionStatus> {
    let auth = app.auth_operation.clone().lock_owned().await;
    tokio::task::spawn_blocking(move || {
        let _auth = auth;
        let user = app
            .session()
            .matching(&lease, |info| info.user.clone())
            .map_err(CommandError::Authentication)?;
        remember_login(&handle, &app, &settings, &user, &lease, &raw_password)
    })
    .await
    .map_err(|_| CommandError::Service("Saved-login worker stopped".into()))?
}

/// Callers own authentication serialization through this whole operation. Native
/// credential writes are not cancellable: revalidate before advertising them,
/// and compensate an obsolete write before a replacement login may proceed.
pub(crate) fn persist_saved_login_checked<R: tauri::Runtime>(
    handle: &tauri::AppHandle<R>,
    settings: &crate::settings::SettingsState,
    user: &User,
    raw_password: &str,
    mut authorize: impl FnMut(&mut dyn FnMut() -> CommandResult<()>) -> CommandResult<()>,
) -> CommandResult<SavedSessionStatus> {
    authorize(&mut || Ok(()))?;
    let policy = settings.get();
    let requested = policy.stay_signed_in;
    let stored = requested
        && crate::session_store::save_with_policy(
            user.login_name(),
            raw_password,
            policy.startup_verification,
        );
    let mut status = SavedSessionStatus::Failed;
    let committed = authorize(&mut || {
        status = if !settings.get().stay_signed_in {
            crate::settings::record_last_user(handle, settings, None);
            SavedSessionStatus::Disabled
        } else if stored
            && crate::settings::record_last_user(
                handle,
                settings,
                Some(user.login_name().to_owned()),
            )
        {
            SavedSessionStatus::Saved
        } else {
            crate::settings::record_last_user(handle, settings, None);
            SavedSessionStatus::Failed
        };
        Ok(())
    });
    if committed.is_err() || !matches!(status, SavedSessionStatus::Saved) {
        // Withdraw resume metadata before possibly blocked native cleanup.
        if settings.get().last_user.as_deref() == Some(user.login_name()) {
            crate::settings::record_last_user(handle, settings, None);
        }
        crate::session_store::clear_with_policy(user.login_name(), policy.startup_verification)
            .map_err(CommandError::Io)?;
    }
    committed?;
    Ok(status)
}

/// Retry only from the unlocked, exact current session. The native runtime owns
/// the account login password; no secret is returned to or retained by the UI.
#[tauri::command]
pub async fn retry_saved_session<R: tauri::Runtime>(
    owner: String,
    password: Option<String>,
    app_handle: tauri::AppHandle<R>,
    app_state: tauri::State<'_, AppState>,
    node_state: tauri::State<'_, crate::chat_commands::NodeState>,
    settings_state: tauri::State<'_, crate::settings::SettingsState>,
) -> CommandResult<SavedSessionStatus> {
    let lease = app_state
        .session()
        .capture()
        .map_err(CommandError::Authorization)?;
    if lease.owner() != owner || app_state.app_lock().is_locked() {
        return Err(CommandError::Authorization("session unavailable".into()));
    }
    let proof = if settings_state.get().stay_signed_in {
        Some(
            crate::app_lock::SensitiveAction::verify(
                &app_state,
                &lease,
                password,
                "save your Mesh-Talk sign-in",
            )
            .await?,
        )
    } else {
        None
    };
    #[cfg(test)]
    if let Some(entered) = app_state.owner_command_captured.lock().unwrap().as_ref() {
        let _ = entered.send("saved-retry-entry");
    }
    let auth = app_state.auth_operation.clone().lock_owned().await;
    let app = app_state.inner().clone();
    let node = node_state.inner().clone();
    let settings = settings_state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let _auth = auth;
        let (user, password) = app
            .session()
            .matching(&lease, |info| {
                (info.user.clone(), info.account_login_password.clone())
            })
            .map_err(CommandError::Authorization)?;
        persist_saved_login_checked(&app_handle, &settings, &user, &password, |commit| {
            let runtime = node.0.blocking_read();
            app.session()
                .matching(&lease, |_| {
                    if app.app_lock().is_locked() {
                        return Err(CommandError::Authorization("app is locked".into()));
                    }
                    node.check_installation(&lease)?;
                    runtime.as_ref().ok_or_else(CommandError::not_started)?;
                    if settings.get().stay_signed_in {
                        proof
                            .as_ref()
                            .ok_or_else(|| {
                                CommandError::Authorization(
                                    "Saved-login preference changed during verification".into(),
                                )
                            })?
                            .commit(commit)
                    } else {
                        commit()
                    }
                })
                .map_err(CommandError::Authorization)?
        })
    })
    .await
    .map_err(|_| CommandError::Service("Saved-login worker stopped".into()))?
}

/// Called inside successful logout's auth-operation guard.
fn forget_logged_out<R: tauri::Runtime>(
    handle: &tauri::AppHandle<R>,
    settings: &crate::settings::SettingsState,
    username: &str,
) -> bool {
    let metadata_cleared = settings.get().last_user.as_deref() != Some(username)
        || crate::settings::record_last_user(handle, settings, None);
    crate::session_store::clear(username) && metadata_cleared
}

#[cfg(test)]
async fn login_impl(
    username: String,
    password: String,
    app_state: &AppState,
) -> CommandResult<AuthOutcome> {
    login_impl_with_totp(username, password, None, app_state, None).await
}

async fn login_impl_with_totp(
    username: String,
    password: String,
    totp: Option<String>,
    app_state: &AppState,
    saved_login: Option<(u64, &crate::settings::SettingsState)>,
) -> CommandResult<AuthOutcome> {
    let auth_operation = app_state.auth_operation.clone().lock_owned().await;
    // Saved credentials describe the session observed at invocation, unlike an
    // explicit manual login. Reauthorize under auth serialization before mutation.
    if let Some((generation, settings)) = saved_login {
        let settings = settings.get();
        if generation != app_state.session().generation()
            || !settings.stay_signed_in
            || settings.last_user.as_deref() != Some(username.as_str())
        {
            return Err(CommandError::Authentication(
                "Saved login superseded".into(),
            ));
        }
    }
    if username.trim().is_empty() || password.trim().is_empty() {
        return Err(CommandError::Validation(
            "Username and password are required".into(),
        ));
    }

    let normalized_username = username.trim().to_string();
    let raw_password = password;

    // The Argon2 password KDF inside auth_service.login is CPU-bound and would pin a tokio
    // worker for its full duration. Run credential verification and its atomic session
    // publication on the blocking pool (AuthService is Arc-cloneable).
    let auth_service = app_state.auth_service().clone();
    let auth_result = {
        let normalized_username = normalized_username.clone();
        let raw_password = raw_password.clone();
        tokio::task::spawn_blocking(move || {
            // The blocking operation owns auth serialization even if its IPC
            // future is cancelled. Publication belongs to this actual result.
            let _auth = auth_operation;
            let (user, token, lease) =
                auth_service.login_session_with_totp(normalized_username, raw_password, totp)?;
            Ok::<_, AuthError>(AuthOutcome {
                user: user.clone(),
                lease,
                result: LoginResult {
                    saved_session: None,
                    success: true,
                    token: Some(token),
                    user: Some(UserInfo::from(user)),
                },
            })
        })
        .await
        .map_err(|e| CommandError::Service(format!("join error: {e}")))?
    };

    match auth_result {
        Ok(outcome) => Ok(outcome),
        Err(AuthError::UserNotFound) | Err(AuthError::InvalidCredentials) => Err(
            CommandError::Authentication("Invalid username or password".into()),
        ),
        Err(AuthError::InvalidInput(msg)) => Err(CommandError::Validation(msg)),
        Err(AuthError::AlreadyLoggedIn) => Err(CommandError::Authentication(
            "A user is already signed in".into(),
        )),
        Err(AuthError::StorageError(msg)) | Err(AuthError::InternalError(msg)) => {
            Err(CommandError::Service(msg))
        }
        Err(other) => Err(CommandError::Service(format!(
            "Failed to login user '{normalized_username}': {other:?}"
        ))),
    }
}

#[tauri::command]
pub async fn logout<R: tauri::Runtime>(
    app_handle: tauri::AppHandle<R>,
    app_state: tauri::State<'_, AppState>,
    node_state: tauri::State<'_, crate::chat_commands::NodeState>,
    settings_state: tauri::State<'_, crate::settings::SettingsState>,
) -> Result<LogoutResult, CommandError> {
    let lease = app_state
        .session()
        .capture()
        .map_err(CommandError::Authentication)?;
    let username = app_state
        .session()
        .matching(&lease, |info| info.user.login_name().to_owned())
        .map_err(CommandError::Authentication)?;
    #[cfg(test)]
    if let Some(entered) = app_state.owner_command_captured.lock().unwrap().as_ref() {
        let _ = entered.send("logout-entry");
    }
    // Clear the session FIRST; only stop the node once logout actually succeeded, so an
    // error path (e.g. no session) can't leave the node torn down with the session intact.
    let (result, retirement_ticket, credential_cleanup) = {
        let auth = app_state.auth_operation.clone().lock_owned().await;
        app_state
            .session()
            .matching(&lease, |_| ())
            .map_err(CommandError::Authentication)?;
        let result = logout_impl(app_state.inner())?;
        app_state.lan_review.stop(&lease);
        mesh_talk_core::transport::diagnostics::stop_current();
        *app_state.drafts.lock().unwrap() = None;
        settings_state.deactivate();
        app_state.app_lock().clear();
        crate::chat_commands::clear_badge_after_logout(&app_handle, app_state.session().clone());
        let ticket = node_state.next_lifecycle_ticket();
        // The worker retains auth serialization even if its caller is cancelled.
        // Retirement below does not wait for an unresponsive native keychain.
        let handle = app_handle.clone();
        let settings = settings_state.inner().clone();
        #[cfg(test)]
        let captured = app_state.owner_command_captured.clone();
        let cleanup = tokio::task::spawn_blocking(move || {
            let _auth = auth;
            let cleared = forget_logged_out(&handle, &settings, &username);
            #[cfg(test)]
            if let Some(entered) = captured.lock().unwrap().as_ref() {
                let _ = entered.send("logout-published");
            }
            cleared
        });
        (result, ticket, cleanup)
    };
    // The child owns retirement, so cancellation of the host caller cannot drop
    // stop's producer joins or release profile serialization prematurely.
    let node = node_state.inner().clone();
    #[cfg(test)]
    let retirement_gate = app_state.logout_retirement_gate.clone();
    let retirement = tokio::spawn(async move {
        node.retire_if_current(retirement_ticket, async move {
            #[cfg(test)]
            {
                let gate = retirement_gate.lock().unwrap().take();
                if let Some((entered, release)) = gate {
                    let _ = entered.send(());
                    let _ = release.await;
                }
            }
        })
        .await;
    });
    retirement
        .await
        .map_err(|_| CommandError::Service("Runtime retirement failed".into()))?;
    let cleared = credential_cleanup
        .await
        .map_err(|_| CommandError::Service("Saved-login cleanup worker stopped".into()))?;
    if !cleared {
        return Err(CommandError::Io("SAVED_LOGIN_CLEANUP_FAILED".into()));
    }
    Ok(result)
}

fn logout_impl(app_state: &AppState) -> CommandResult<LogoutResult> {
    *app_state.totp_pending.lock().unwrap() = None;
    let session = require_session(app_state)?;
    app_state
        .auth_service()
        .logout(session.token.clone())
        .map_err(|e| CommandError::Service(format!("Failed to logout: {e:?}")))?;
    Ok(LogoutResult { success: true })
}

#[tauri::command]
pub async fn register(
    username: String,
    password: String,
    app_state: tauri::State<'_, AppState>,
) -> Result<RegisterResult, CommandError> {
    register_impl(username, password, app_state.inner()).await
}

async fn register_impl(
    username: String,
    password: String,
    app_state: &AppState,
) -> CommandResult<RegisterResult> {
    if username.trim().is_empty() || password.trim().is_empty() {
        return Err(CommandError::Validation(
            "Username and password are required".into(),
        ));
    }

    let normalized_password = password.trim().to_string();
    if normalized_password.len() < 8 {
        return Err(CommandError::Validation(
            "Password must be at least 8 characters".into(),
        ));
    }

    // The Argon2 password KDF inside auth_service.register is CPU-bound; run it on the
    // blocking pool so it doesn't pin a tokio worker (AuthService is Arc-cloneable).
    let auth_service = app_state.auth_service().clone();
    let register_result = tokio::task::spawn_blocking(move || {
        auth_service.register(username, normalized_password, "127.0.0.1:7000".into())
    })
    .await
    .map_err(|e| CommandError::Service(format!("join error: {e}")))?;

    let user = match register_result {
        Ok(user) => user,
        Err(AuthError::UserAlreadyExists) => {
            return Err(CommandError::Validation("Username already exists".into()));
        }
        Err(AuthError::PasswordTooWeak) => {
            return Err(CommandError::Validation(
                "Password must be at least 8 characters".into(),
            ));
        }
        Err(AuthError::InvalidInput(msg)) => return Err(CommandError::Validation(msg)),
        Err(AuthError::StorageError(msg)) | Err(AuthError::InternalError(msg)) => {
            return Err(CommandError::Service(msg));
        }
        Err(other) => {
            return Err(CommandError::Service(format!(
                "Failed to register user: {other:?}"
            )));
        }
    };

    Ok(RegisterResult {
        success: true,
        user: Some(UserInfo::from(user)),
    })
}

/// Change the current user's editable display name (nickname). Persists it (verifying the
/// session password), updates the in-memory session, and — if the node is running —
/// re-signs and hot-swaps its announce so peers see the new name within ~2s (an immediate
/// re-announce is fired too). The login `username` is unchanged; only the peer-facing name
/// moves. Returns the updated user.
#[tauri::command]
pub async fn rename_account(
    new_display_name: String,
    app_state: tauri::State<'_, AppState>,
    node_state: tauri::State<'_, crate::chat_commands::NodeState>,
) -> Result<UserInfo, CommandError> {
    let lease = app_state
        .session()
        .capture()
        .map_err(CommandError::Authentication)?;
    #[cfg(test)]
    if let Some(entered) = app_state.owner_command_captured.lock().unwrap().as_ref() {
        let _ = entered.send("rename-entry");
    }
    let auth = app_state.auth_operation.clone().lock_owned().await;
    let session = app_state
        .session()
        .matching(&lease, |info| info.clone())
        .map_err(CommandError::Authentication)?;

    // Persist to the identity store. The Argon2 password verify inside is CPU-bound, so
    // run it on the blocking pool (AuthService is Arc-cloneable).
    let auth_service = app_state.auth_service().clone();
    let password = session.password.clone();
    let name_for_store = new_display_name.clone();
    let rename_lease = lease.clone();
    let updated = tokio::task::spawn_blocking(move || {
        let _auth = auth;
        auth_service.rename_session(&rename_lease, &password, &name_for_store)
    })
    .await
    .map_err(|e| CommandError::Service(format!("join error: {e}")))?
    .map_err(|e| match e {
        AuthError::InvalidInput(msg) => CommandError::Validation(msg),
        AuthError::InvalidCredentials => CommandError::Authentication("Invalid password".into()),
        AuthError::NotLoggedIn => {
            CommandError::Authentication("User session not found. Please login.".into())
        }
        AuthError::StorageError(msg) | AuthError::InternalError(msg) => CommandError::Service(msg),
        other => CommandError::Service(format!("Failed to rename: {other:?}")),
    })?;

    // Auth serialization was released by the joined persistence/publication
    // operation before waiting for the runtime lifecycle lock.
    #[cfg(test)]
    if let Some(entered) = app_state.owner_command_captured.lock().unwrap().as_ref() {
        let _ = entered.send("rename-published");
    }

    // Hot-swap the live node's announce if it's running. A no-op before the node starts —
    // the new name is persisted and gets advertised on next login regardless.
    {
        #[cfg(test)]
        {
            let gate = app_state.rename_hot_gate.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                let _ = entered.send(());
                let _ = release.await;
            }
        }
        let guard = node_state.0.read().await;
        app_state
            .session()
            .matching(&lease, |info| {
                if node_state.check_installation(&lease).is_err() {
                    return Ok::<_, CommandError>(());
                }
                if let Some(rt) = guard
                    .as_ref()
                    .filter(|rt| rt.host_account_id() == Some(lease.owner()))
                {
                    rt.try_set_display_name(&info.user.display_name)
                        .map_err(CommandError::from)?;
                }
                Ok(())
            })
            .map_err(CommandError::Authentication)??;
    }

    Ok(UserInfo::from(updated))
}

fn require_session(state: &AppState) -> CommandResult<crate::state::SessionInfo> {
    state
        .session()
        .get()
        .ok_or_else(|| CommandError::Authentication("User session not found. Please login.".into()))
}

/// Resume the node after device linking with its newly persisted account secret.
#[tauri::command]
pub async fn adopt_linked_account<R: tauri::Runtime>(
    app_handle: tauri::AppHandle<R>,
    app_state: tauri::State<'_, AppState>,
    node_state: tauri::State<'_, crate::chat_commands::NodeState>,
) -> Result<(), CommandError> {
    crate::linked_account::adopt_linked_account(app_handle, &app_state, &node_state).await
}

#[cfg(test)]
mod tests {
    use tauri::Manager;
    struct AuthFixture {
        root: tempfile::TempDir,
        app_state: AppState,
        node: crate::chat_commands::NodeState,
        settings: crate::settings::SettingsState,
        webview: tauri::WebviewWindow<tauri::test::MockRuntime>,
        alice: String,
        bob: String,
    }

    impl AuthFixture {
        fn new(label: &str) -> Self {
            let root = tempfile::tempdir().unwrap();
            let auth = crate::services::auth_service::AuthService::new(std::sync::Arc::new(
                mesh_talk_core::identity::manager::IdentityManager::new(
                    mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
                ),
            ));
            let alice = format!("owneripc-{label}-alice");
            let bob = format!("owneripc-{label}-bob");
            auth.register(alice.clone(), "password-a".into(), "fixture".into())
                .unwrap();
            auth.register(bob.clone(), "password-b".into(), "fixture".into())
                .unwrap();
            let app_state = AppState::new(auth);
            let signed_in = tauri::async_runtime::block_on(login_impl(
                alice.clone(),
                " password-a ".into(),
                &app_state,
            ))
            .unwrap();
            let node = crate::chat_commands::NodeState::empty();
            let runtime = tauri::async_runtime::block_on(mesh_talk_core::node::NodeRuntime::start(
                root.path(),
                signed_in.lease.owner(),
                "Alice",
                " password-a ",
                0,
                |_| {},
                |_| {},
                |_| {},
                |_| {},
                |_| {},
            ))
            .unwrap();
            *node.0.blocking_write() = Some(runtime);
            let settings =
                crate::settings::SettingsState::isolated(root.path().join("settings.json"));
            let mut value = settings.get();
            value.stay_signed_in = true;
            settings.set(value);
            let app = tauri::test::mock_builder()
                .manage(app_state.clone())
                .manage(app_state.app_lock().clone())
                .manage(node.clone())
                .manage(crate::reception_host::ReceptionHostState::default())
                .manage(crate::trust::TrustState::default())
                .manage(settings.clone())
                .invoke_handler(tauri::generate_handler![
                    login,
                    auto_login,
                    retry_saved_session,
                    clear_saved_session,
                    crate::settings::set_app_settings,
                    crate::app_lock::lock_app,
                    adopt_linked_account,
                    rename_account,
                    logout,
                    crate::owner_commands::owner_node_identity,
                    crate::chat_commands::file_statuses,
                    crate::chat_commands::attachment_receive_policy,
                    crate::chat_commands::set_attachment_global_auto,
                    crate::chat_commands::set_attachment_contact_auto,
                    crate::chat_commands::decide_attachment,
                    crate::chat_commands::save_file_to_dir,
                    crate::chat_commands::read_media
                ])
                .build(tauri::test::mock_context(tauri::test::noop_assets()))
                .unwrap();
            let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
                .build()
                .unwrap();
            *node.4.lock().unwrap() = Some((root.path().to_owned(), 0));
            remember_login(
                webview.app_handle(),
                &app_state,
                &settings,
                &signed_in.user,
                &signed_in.lease,
                " password-a ",
            )
            .unwrap();
            Self {
                root,
                app_state,
                node,
                settings,
                webview,
                alice,
                bob,
            }
        }

        fn login_bob(&self) -> AuthOutcome {
            tauri::async_runtime::block_on(login_impl(
                self.bob.clone(),
                "password-b".into(),
                &self.app_state,
            ))
            .unwrap()
        }

        fn wait_phase(receiver: &std::sync::mpsc::Receiver<&'static str>, phase: &str) {
            loop {
                if receiver
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap()
                    == phase
                {
                    return;
                }
            }
        }
    }

    impl Drop for AuthFixture {
        fn drop(&mut self) {
            let _startup = self.node.test_startup_gate().blocking_lock();
            // A detached login startup may still be queued behind this gate.
            // Retire its authority before releasing the fixture's profile root.
            self.node.next_lifecycle_ticket();
            let old = self.node.0.blocking_write().take();
            if let Some(old) = old {
                tauri::async_runtime::block_on(old.stop());
            }
            crate::session_store::clear(&self.alice);
            crate::session_store::clear(&self.bob);
        }
    }

    #[test]
    fn owner_scoped_node_handle_rejects_same_owner_replacement_while_queued() {
        use std::future::{Future, poll_fn};
        use std::task::Poll;
        let fixture = AuthFixture::new("settings-node-generation");
        let session = fixture.app_state.session();
        let current = session.get().unwrap();
        let owner = current.user.user_id.clone();
        tauri::async_runtime::block_on(async {
            // Bind this manually opened fixture through the production install
            // interface before checking the installation's session generation.
            let runtime = fixture.node.0.write().await.take().unwrap();
            let authority = crate::chat_commands::RuntimeAuthority::request(
                session.clone(),
                session.capture().unwrap(),
                fixture.node.clone(),
            )
            .unwrap();
            assert!(authority.begin().await.unwrap().install(runtime).await);
            let guard = fixture.node.0.write().await;
            let pending = fixture.node.node_for_owner(session, &owner);
            tokio::pin!(pending);
            // Poll the real interface into its runtime wait, without sleeps.
            poll_fn(|cx| {
                assert!(pending.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            session.publish("replacement".into(), current.user, current.password);
            drop(guard);
            assert!(
                pending.await.is_none(),
                "queued work must not adopt a new session lease"
            );
            assert!(
                fixture.node.node_for_owner(session, &owner).await.is_none(),
                "same-owner replacement must not authorize the prior installation"
            );
        });
    }

    #[test]
    fn owner_scoped_node_handle_requires_matching_session_and_runtime() {
        let fixture = AuthFixture::new("settings-node-owner");
        let alice_owner = fixture
            .app_state
            .session()
            .capture()
            .unwrap()
            .owner()
            .to_owned();
        assert!(
            tauri::async_runtime::block_on(
                fixture
                    .node
                    .node_for_owner(fixture.app_state.session(), &alice_owner)
            )
            .is_some()
        );
        assert!(
            tauri::async_runtime::block_on(
                fixture
                    .node
                    .node_for_owner(fixture.app_state.session(), "another-owner")
            )
            .is_none()
        );

        let bob_owner = "replacement-owner";
        fixture.app_state.session().publish(
            "replacement".into(),
            fixture_user(bob_owner),
            "pw".into(),
        );
        assert!(
            tauri::async_runtime::block_on(
                fixture
                    .node
                    .node_for_owner(fixture.app_state.session(), &alice_owner)
            )
            .is_none()
        );
        assert!(
            tauri::async_runtime::block_on(
                fixture
                    .node
                    .node_for_owner(fixture.app_state.session(), bob_owner)
            )
            .is_none()
        );
    }

    fn invoke_auth(
        webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
        cmd: &str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, serde_json::Value> {
        tauri::test::get_ipc_response(
            webview,
            tauri::webview::InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: tauri::ipc::InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.into(),
            },
        )
        .map(|body| body.deserialize::<serde_json::Value>().unwrap())
    }

    #[test]
    fn attachment_ipc_enforces_bounded_queries_and_persists_receive_policy() {
        let fixture = AuthFixture::new("attachment-ipc");
        let account = "a".repeat(32);
        let policy = || {
            invoke_auth(
                &fixture.webview,
                "attachment_receive_policy",
                serde_json::json!({ "account": account }),
            )
            .unwrap()
        };
        assert_eq!(
            policy(),
            serde_json::json!({ "global_auto": false, "video_auto": true, "contact_auto": null })
        );
        assert_eq!(
            invoke_auth(
                &fixture.webview,
                "file_statuses",
                serde_json::json!({ "fileConvs": [] }),
            )
            .unwrap(),
            serde_json::json!([])
        );
        let unknown_file = "00".repeat(32);
        assert_eq!(
            invoke_auth(
                &fixture.webview,
                "file_statuses",
                serde_json::json!({ "fileConvs": [unknown_file.clone()] }),
            )
            .unwrap(),
            serde_json::json!([{
                "file_conv": unknown_file,
                "done": 0,
                "total": 0,
                "ready": false,
                "consent": null,
                "short_custody_elapsed": false,
                "custody_confirmed": false,
                "group_custody_pending": false
            }])
        );
        assert!(
            invoke_auth(
                &fixture.webview,
                "file_statuses",
                serde_json::json!({ "fileConvs": vec!["00"; 501] }),
            )
            .is_err()
        );
        invoke_auth(
            &fixture.webview,
            "set_attachment_global_auto",
            serde_json::json!({ "auto": true }),
        )
        .unwrap();
        assert_eq!(policy()["global_auto"], true);
        invoke_auth(
            &fixture.webview,
            "set_attachment_global_auto",
            serde_json::json!({ "auto": false, "video": true }),
        )
        .unwrap();
        assert_eq!(policy()["video_auto"], false);
        assert_eq!(policy()["global_auto"], true);
        invoke_auth(
            &fixture.webview,
            "set_attachment_contact_auto",
            serde_json::json!({ "account": account, "auto": false }),
        )
        .unwrap();
        assert_eq!(policy()["contact_auto"], false);
        invoke_auth(
            &fixture.webview,
            "set_attachment_contact_auto",
            serde_json::json!({ "account": account, "auto": null }),
        )
        .unwrap();
        assert_eq!(policy()["contact_auto"], serde_json::Value::Null);
        assert_eq!(
            invoke_auth(
                &fixture.webview,
                "attachment_receive_policy",
                serde_json::json!({ "account": null }),
            )
            .unwrap()["global_auto"],
            true
        );
        assert!(
            invoke_auth(
                &fixture.webview,
                "set_attachment_contact_auto",
                serde_json::json!({ "account": "invalid", "auto": true }),
            )
            .is_err()
        );
        for command in [
            "decide_attachment",
            "save_file_to_dir",
            "read_media",
            "read_media_preview",
        ] {
            let body = match command {
                "decide_attachment" => serde_json::json!({ "fileConv": "invalid", "accept": true }),
                "save_file_to_dir" => serde_json::json!({ "fileConv": "invalid", "dir": "/tmp" }),
                _ => serde_json::json!({ "fileConv": "invalid" }),
            };
            assert!(invoke_auth(&fixture.webview, command, body).is_err());
        }
        assert!(
            invoke_auth(
                &fixture.webview,
                "decide_attachment",
                serde_json::json!({ "fileConv": unknown_file, "accept": true }),
            )
            .is_err()
        );
        assert!(
            invoke_auth(
                &fixture.webview,
                "read_media",
                serde_json::json!({ "fileConv": unknown_file }),
            )
            .is_err()
        );
    }

    #[test]
    fn stale_login_credential_result_and_original_logout_cleanup_preserve_new_owner_metadata() {
        let fixture = AuthFixture::new("metadata");
        let stale = fixture.app_state.session().capture().unwrap();
        let stale_user = fixture.app_state.session().get().unwrap().user;
        let raw = fixture
            .node
            .0
            .blocking_write()
            .as_ref()
            .unwrap()
            .restart_password()
            .to_string();
        assert_eq!(raw, " password-a ");
        assert_eq!(
            fixture.app_state.session().get().unwrap().password,
            "password-a"
        );
        {
            let _auth = fixture.app_state.auth_operation.blocking_lock();
            logout_impl(&fixture.app_state).unwrap();
            forget_logged_out(
                fixture.webview.app_handle(),
                &fixture.settings,
                &fixture.alice,
            );
        }
        let bob = fixture.login_bob();
        remember_login(
            fixture.webview.app_handle(),
            &fixture.app_state,
            &fixture.settings,
            &bob.user,
            &bob.lease,
            " password-b ",
        )
        .unwrap();
        assert!(
            remember_login(
                fixture.webview.app_handle(),
                &fixture.app_state,
                &fixture.settings,
                &stale_user,
                &stale,
                "old wrong password"
            )
            .is_err()
        );
        // Production forget helper is tested against a later B snapshot too;
        // the actual logout command executes it under auth serialization.
        forget_logged_out(
            fixture.webview.app_handle(),
            &fixture.settings,
            &fixture.alice,
        );
        assert_eq!(
            crate::session_store::load(&fixture.bob).as_deref(),
            Some(" password-b ")
        );
        assert_eq!(
            fixture.settings.get().last_user.as_deref(),
            Some(fixture.bob.as_str())
        );
        let persisted: serde_json::Value = serde_json::from_slice(
            &std::fs::read(fixture.root.path().join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(persisted["last_user"], fixture.bob);
        // Credential provider is cfg(test) memory-backed, while auth service,
        // session generation, settings state + isolated JSON and runtime are real.
    }

    #[test]
    fn registered_auth_fixture_teardown_rejects_queued_startup() {
        let fixture = AuthFixture::new("queued-startup-teardown");
        let node = fixture.node.clone();
        let root = fixture.root.path().to_owned();
        // Production allocates this authority synchronously before spawning the
        // startup task. Keep begin unpolled until teardown wins the startup gate.
        let queued = crate::chat_commands::RuntimeAuthority::request(
            fixture.app_state.session().clone(),
            fixture.app_state.session().capture().unwrap(),
            node.clone(),
        )
        .unwrap();
        drop(fixture);
        assert!(
            !root.exists(),
            "fixture teardown must remove its profile root"
        );
        tauri::async_runtime::block_on(async {
            assert!(
                queued.begin().await.is_err(),
                "fixture teardown must reject queued startup authority"
            );
            assert!(node.0.read().await.is_none());
        });
        assert!(
            !root.exists(),
            "queued startup must not recreate fixture data"
        );
    }

    #[test]
    fn registered_login_reports_unsaved_when_resume_metadata_cannot_be_written() {
        let fixture = AuthFixture::new("save-metadata-failure");
        let path = fixture.root.path().join("settings.json");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let result = invoke_auth(
            &fixture.webview,
            "login",
            serde_json::json!({"username": fixture.alice, "password": " password-a "}),
        )
        .unwrap();
        assert_eq!(result["success"], true);
        assert_eq!(result["saved_session"], "failed");
        assert!(fixture.settings.get().last_user.is_none());
        assert!(crate::session_store::load(&fixture.alice).is_none());
    }

    #[test]
    fn denied_saved_session_retry_keeps_existing_credential_unchanged() {
        let fixture = AuthFixture::new("denied-saved-retry");
        let owner = fixture
            .app_state
            .session()
            .capture()
            .unwrap()
            .owner()
            .to_owned();
        assert!(crate::session_store::save(
            &fixture.alice,
            "existing credential"
        ));
        let last_user = fixture.settings.get().last_user;
        fixture.app_state.app_lock().set_identity_verifier(|| {
            Err(CommandError::Authentication("Verification canceled".into()))
        });
        let error = invoke_auth(
            &fixture.webview,
            "retry_saved_session",
            serde_json::json!({"owner": owner}),
        )
        .unwrap_err();
        assert_eq!(error["kind"], "auth");
        assert_eq!(
            crate::session_store::load(&fixture.alice).as_deref(),
            Some("existing credential")
        );
        assert_eq!(fixture.settings.get().last_user, last_user);
    }

    #[test]
    fn saved_session_provider_does_not_block_app_lock_or_publish_after_lock() {
        let fixture = AuthFixture::new("saved-provider-liveness");
        fixture
            .app_state
            .app_lock()
            .set_identity_verifier(|| Ok(()));
        let owner = fixture
            .app_state
            .session()
            .capture()
            .unwrap()
            .owner()
            .to_owned();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        crate::session_store::before_next_io(
            &fixture.alice,
            "save",
            Box::new(move || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }),
        );
        let webview = fixture.webview.clone();
        let retry = std::thread::spawn(move || {
            invoke_auth(
                &webview,
                "retry_saved_session",
                serde_json::json!({"owner": owner}),
            )
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let webview = fixture.webview.clone();
        let lock = std::thread::spawn(move || {
            let result = invoke_auth(&webview, "lock_app", serde_json::json!({}));
            locked_tx.send(result.is_ok()).unwrap();
            result
        });
        let responsive = locked_rx.recv_timeout(std::time::Duration::from_millis(250));
        // Always release the fake OS provider before asserting, including on RED.
        release_tx.send(()).unwrap();
        let retried = retry.join().unwrap();
        lock.join().unwrap().unwrap();
        assert_eq!(
            responsive,
            Ok(true),
            "keychain I/O retained global session or app-lock state"
        );
        assert!(
            retried.is_err(),
            "late keychain write survived a locked-session revision"
        );
        assert!(crate::session_store::load(&fixture.alice).is_none());
        assert!(fixture.settings.get().last_user.is_none());
    }

    #[test]
    fn logout_reports_removal_failure_after_retiring_the_original_session() {
        let fixture = AuthFixture::new("logout-remove-failed");
        crate::session_store::save(&fixture.alice, "saved");
        crate::session_store::fail_local_clear_after_removal(&fixture.alice);
        let error = invoke_auth(&fixture.webview, "logout", serde_json::json!({})).unwrap_err();
        assert_eq!(error["message"], "SAVED_LOGIN_CLEANUP_FAILED");
        assert!(fixture.app_state.session().get().is_none());
        assert!(crate::session_store::load(&fixture.alice).is_none());
    }

    #[test]
    fn logout_retires_runtime_while_native_credential_cleanup_is_blocked() {
        let fixture = AuthFixture::new("logout-provider-liveness");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        crate::session_store::before_next_io(
            &fixture.alice,
            "clear",
            Box::new(move || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }),
        );
        let webview = fixture.webview.clone();
        let logout =
            std::thread::spawn(move || invoke_auth(&webview, "logout", serde_json::json!({})));
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let signed_out = fixture.app_state.session().get().is_none();
        let serialized = fixture.app_state.auth_operation.try_lock().is_err();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let retired = loop {
            if fixture
                .node
                .0
                .try_read()
                .is_ok_and(|runtime| runtime.is_none())
            {
                break true;
            }
            if std::time::Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let forgotten = fixture.settings.get().last_user.is_none();
        release_tx.send(()).unwrap();
        logout.join().unwrap().unwrap();
        assert!(
            signed_out && forgotten,
            "blocked cleanup retained a published saved session"
        );
        assert!(
            retired,
            "blocked keychain cleanup delayed runtime retirement"
        );
        assert!(
            serialized,
            "replacement authentication overtook native cleanup"
        );
    }

    #[test]
    fn cancelled_saved_login_caller_retains_auth_until_native_write_finishes() {
        let fixture = AuthFixture::new("cancelled-provider-owner");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        crate::session_store::before_next_io(
            &fixture.alice,
            "save",
            Box::new(move || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }),
        );
        let task = tauri::async_runtime::spawn(remember_login_owned(
            fixture.webview.app_handle().clone(),
            fixture.app_state.clone(),
            fixture.settings.clone(),
            fixture.app_state.session().capture().unwrap(),
            " password-a ".into(),
        ));
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        task.abort();
        let responsive = fixture.app_state.session().get().is_some();
        let serialized = fixture.app_state.auth_operation.try_lock().is_err();
        release_tx.send(()).unwrap();
        let _finished = fixture.app_state.auth_operation.blocking_lock();
        assert!(responsive, "cancelled native work retained session state");
        assert!(
            serialized,
            "cancellation released authentication before the native write completed"
        );
        assert_eq!(
            crate::session_store::load(&fixture.alice).as_deref(),
            Some(" password-a ")
        );
    }

    #[test]
    fn queued_saved_session_clear_preserves_replacement_login_for_the_same_user() {
        let fixture = AuthFixture::new("queued-saved-clear");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
        let auth = fixture.app_state.auth_operation.blocking_lock();
        let webview = fixture.webview.clone();
        let clear = std::thread::spawn(move || {
            invoke_auth(&webview, "clear_saved_session", serde_json::json!({}))
        });
        AuthFixture::wait_phase(&entered_rx, "saved-clear-entry");
        logout_impl(&fixture.app_state).unwrap();
        fixture
            .app_state
            .auth_service()
            .login_session(fixture.alice.clone(), "password-a".into())
            .unwrap();
        crate::session_store::save(&fixture.alice, "replacement credential");
        drop(auth);
        clear.join().unwrap().unwrap();
        assert_eq!(
            crate::session_store::load(&fixture.alice).as_deref(),
            Some("replacement credential")
        );
        assert_eq!(
            fixture.settings.get().last_user.as_deref(),
            Some(fixture.alice.as_str())
        );
    }

    #[test]
    fn saved_session_settings_cleanup_does_not_block_app_lock() {
        let fixture = AuthFixture::new("settings-provider-liveness");
        let owner = fixture
            .app_state
            .session()
            .capture()
            .unwrap()
            .owner()
            .to_owned();
        fixture.settings.activate(&owner).unwrap();
        let settings = fixture.settings.get();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        crate::session_store::before_next_io(
            &fixture.alice,
            "clear",
            Box::new(move || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }),
        );
        let webview = fixture.webview.clone();
        let change = std::thread::spawn(move || {
            invoke_auth(
                &webview,
                "set_app_settings",
                serde_json::json!({
                    "owner": owner, "settings": settings, "patch": {"stay_signed_in": false}
                }),
            )
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let webview = fixture.webview.clone();
        let lock = std::thread::spawn(move || {
            locked_tx
                .send(invoke_auth(&webview, "lock_app", serde_json::json!({})).is_ok())
                .unwrap();
        });
        let responsive = locked_rx.recv_timeout(std::time::Duration::from_millis(250));
        release_tx.send(()).unwrap();
        change.join().unwrap().unwrap();
        lock.join().unwrap();
        assert_eq!(
            responsive,
            Ok(true),
            "settings cleanup retained session or app-lock authority during native I/O"
        );
        assert!(!fixture.settings.get().stay_signed_in);
        assert!(crate::session_store::load(&fixture.alice).is_none());
    }

    #[test]
    fn saved_session_settings_cleanup_preserves_live_policy_and_replacement_write() {
        let fixture = AuthFixture::new("settings-provider-policy");
        let owner = fixture
            .app_state
            .session()
            .capture()
            .unwrap()
            .owner()
            .to_owned();
        fixture.settings.activate(&owner).unwrap();
        let settings = fixture.settings.get();
        let (account, node) = {
            let runtime = fixture.node.0.blocking_read();
            let runtime = runtime.as_ref().unwrap();
            (runtime.account_id().to_owned(), runtime.handle())
        };
        assert!(!node.physical_lan_only());
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        crate::session_store::before_next_io(
            &fixture.alice,
            "clear",
            Box::new(move || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }),
        );
        let webview = fixture.webview.clone();
        let change = std::thread::spawn(move || {
            invoke_auth(
                &webview,
                "set_app_settings",
                serde_json::json!({
                    "owner": owner, "expectedAccount": account, "settings": settings,
                    "patch": {"stay_signed_in": false, "physical_lan_only": true}
                }),
            )
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !node.physical_lan_only() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let applied = node.physical_lan_only();
        let app = fixture.app_state.clone();
        let username = fixture.alice.clone();
        let (replaced_tx, replaced_rx) = std::sync::mpsc::channel();
        let replacement = std::thread::spawn(move || {
            let _auth = app.auth_operation.blocking_lock();
            crate::session_store::save(&username, "replacement credential");
            replaced_tx.send(()).unwrap();
        });
        let overtook = replaced_rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .is_ok();
        release_tx.send(()).unwrap();
        change.join().unwrap().unwrap();
        replacement.join().unwrap();
        assert!(
            applied,
            "blocked credential cleanup postponed committed network privacy policy"
        );
        assert!(
            !overtook,
            "replacement credential write overtook settings cleanup"
        );
        assert_eq!(
            crate::session_store::load(&fixture.alice).as_deref(),
            Some("replacement credential")
        );
    }

    #[test]
    fn saved_session_migration_load_serializes_replacement_native_write() {
        let fixture = AuthFixture::new("migration-provider-owner");
        logout_impl(&fixture.app_state).unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let username = fixture.alice.clone();
        crate::session_store::before_next_io(
            &fixture.alice,
            "load",
            Box::new(move || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                // macOS legacy load can migrate a biometric item into the standard store.
                crate::session_store::save(&username, " password-a ");
            }),
        );
        let webview = fixture.webview.clone();
        let automatic =
            std::thread::spawn(move || invoke_auth(&webview, "auto_login", serde_json::json!({})));
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let serialized = fixture.app_state.auth_operation.try_lock().is_err();
        let app = fixture.app_state.clone();
        let username = fixture.alice.clone();
        let (replaced_tx, replaced_rx) = std::sync::mpsc::channel();
        let replacement = std::thread::spawn(move || {
            let _auth = app.auth_operation.blocking_lock();
            crate::session_store::save(&username, "replacement credential");
            replaced_tx.send(()).unwrap();
        });
        let overtook = replaced_rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .is_ok();
        release_tx.send(()).unwrap();
        automatic.join().unwrap().unwrap();
        replacement.join().unwrap();
        assert!(
            serialized && !overtook,
            "migration-containing load did not retain native credential ordering"
        );
        assert_eq!(
            crate::session_store::load(&fixture.alice).as_deref(),
            Some("replacement credential")
        );
    }

    #[test]
    fn registered_queued_saved_session_retry_cannot_save_after_same_account_relogin() {
        let fixture = AuthFixture::new("queued-saved-retry");
        fixture
            .app_state
            .app_lock()
            .set_identity_verifier(|| Ok(()));
        let owner = fixture
            .app_state
            .session()
            .capture()
            .unwrap()
            .owner()
            .to_owned();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
        let auth = fixture.app_state.auth_operation.blocking_lock();
        let webview = fixture.webview.clone();
        let retry = std::thread::spawn(move || {
            invoke_auth(
                &webview,
                "retry_saved_session",
                serde_json::json!({"owner": owner}),
            )
        });
        AuthFixture::wait_phase(&entered_rx, "saved-retry-entry");
        logout_impl(&fixture.app_state).unwrap();
        fixture
            .app_state
            .auth_service()
            .login_session(fixture.alice.clone(), "password-a".into())
            .unwrap();
        crate::session_store::clear(&fixture.alice);
        drop(auth);
        assert!(retry.join().unwrap().is_err());
        assert!(crate::session_store::load(&fixture.alice).is_none());
    }

    #[test]
    fn registered_saved_session_retry_preserves_raw_secret_and_checks_owner_and_preference() {
        let fixture = AuthFixture::new("saved-retry");
        let owner = fixture
            .app_state
            .session()
            .capture()
            .unwrap()
            .owner()
            .to_owned();
        crate::session_store::clear(&fixture.alice);
        assert!(
            invoke_auth(
                &fixture.webview,
                "retry_saved_session",
                serde_json::json!({"owner": "wrong"})
            )
            .is_err()
        );
        assert!(crate::session_store::load(&fixture.alice).is_none());
        fixture
            .app_state
            .app_lock()
            .set_identity_verifier(|| Ok(()));
        let result = invoke_auth(
            &fixture.webview,
            "retry_saved_session",
            serde_json::json!({"owner": owner}),
        )
        .unwrap();
        assert_eq!(result, "saved");
        assert_eq!(
            crate::session_store::load(&fixture.alice).as_deref(),
            Some(" password-a ")
        );
        let mut settings = fixture.settings.get();
        settings.stay_signed_in = false;
        fixture.settings.set(settings);
        let result = invoke_auth(
            &fixture.webview,
            "retry_saved_session",
            serde_json::json!({"owner": owner}),
        )
        .unwrap();
        assert_eq!(result, "disabled");
        assert!(crate::session_store::load(&fixture.alice).is_none());
        invoke_auth(&fixture.webview, "lock_app", serde_json::json!({})).unwrap();
        assert!(
            invoke_auth(
                &fixture.webview,
                "retry_saved_session",
                serde_json::json!({"owner": owner})
            )
            .is_err()
        );
    }

    #[test]
    fn registered_auto_login_preserves_unlocked_live_session_and_runtime() {
        let fixture = AuthFixture::new("warm-renderer-resume");
        let login = invoke_auth(
            &fixture.webview,
            "login",
            serde_json::json!({"username":fixture.alice,"password":" password-a "}),
        )
        .unwrap();
        let lease = fixture.app_state.session().capture().unwrap();
        tauri::async_runtime::block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while !fixture.node.test_installed_for(&lease) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        });
        let owner = login["user"]["id"].as_str().unwrap();
        let before = invoke_auth(
            &fixture.webview,
            "owner_node_identity",
            serde_json::json!({"owner":owner}),
        )
        .unwrap();
        let token = fixture.app_state.session().get().unwrap().token;
        let ticket = fixture.node.test_lifecycle_ticket();
        crate::session_store::before_next_io(
            &fixture.alice,
            "load",
            Box::new(|| panic!("warm renderer resume must not read saved credentials")),
        );
        for consent in [false, true] {
            let mut settings = fixture.settings.get();
            settings.stay_signed_in = consent;
            fixture.settings.set(settings);
            let automatic =
                invoke_auth(&fixture.webview, "auto_login", serde_json::json!({})).unwrap();
            assert_eq!(automatic, login["user"]);
            assert_eq!(fixture.app_state.session().generation(), lease.generation());
            assert_eq!(fixture.app_state.session().get().unwrap().token, token);
            assert_eq!(fixture.node.test_lifecycle_ticket(), ticket);
            let after = invoke_auth(
                &fixture.webview,
                "owner_node_identity",
                serde_json::json!({"owner":owner}),
            )
            .unwrap();
            assert_eq!(after["runtime_id"], before["runtime_id"]);
        }
        invoke_auth(&fixture.webview, "lock_app", serde_json::json!({})).unwrap();
        assert!(invoke_auth(&fixture.webview, "auto_login", serde_json::json!({})).is_err());
        assert_eq!(fixture.app_state.session().generation(), lease.generation());
        assert_eq!(fixture.node.test_lifecycle_ticket(), ticket);
    }

    #[test]
    fn registered_auto_login_after_logout_resumes_only_a_newly_authenticated_owner() {
        let fixture = AuthFixture::new("warm-renderer-logout-switch");
        let mut settings = fixture.settings.get();
        settings.stay_signed_in = false;
        fixture.settings.set(settings);
        invoke_auth(&fixture.webview, "logout", serde_json::json!({})).unwrap();
        let signed_out_generation = fixture.app_state.session().generation();
        let ticket = fixture.node.test_lifecycle_ticket();
        assert_eq!(
            invoke_auth(&fixture.webview, "auto_login", serde_json::json!({})).unwrap(),
            serde_json::Value::Null
        );
        assert!(fixture.app_state.session().get().is_none());
        assert_eq!(
            fixture.app_state.session().generation(),
            signed_out_generation
        );
        assert_eq!(fixture.node.test_lifecycle_ticket(), ticket);
        let switched = invoke_auth(
            &fixture.webview,
            "login",
            serde_json::json!({"username":fixture.bob,"password":"password-b"}),
        )
        .unwrap();
        let generation = fixture.app_state.session().generation();
        assert_eq!(
            invoke_auth(&fixture.webview, "auto_login", serde_json::json!({})).unwrap(),
            switched["user"]
        );
        assert_eq!(fixture.app_state.session().generation(), generation);
    }

    #[test]
    fn registered_login_and_auto_login_publish_actual_owner_and_preserve_raw_runtime_password() {
        let fixture = AuthFixture::new("login");
        let old_device = fixture
            .node
            .0
            .blocking_write()
            .as_ref()
            .unwrap()
            .user_id()
            .to_owned();
        let result = invoke_auth(
            &fixture.webview,
            "login",
            serde_json::json!({"username":fixture.alice, "password":" password-a "}),
        )
        .unwrap();
        assert_eq!(result["success"], true);
        assert_eq!(result["saved_session"], "saved");
        assert_eq!(result["user"]["username"], fixture.alice);
        let wait_installed = || {
            tauri::async_runtime::block_on(async {
                let lease = fixture.app_state.session().capture().unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    loop {
                        let installed = fixture.node.test_installed_for(&lease);
                        if installed {
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
            })
        };
        wait_installed();
        let identity = invoke_auth(
            &fixture.webview,
            "owner_node_identity",
            serde_json::json!({"owner": result["user"]["id"]}),
        )
        .unwrap();
        assert_eq!(identity["device_id"], old_device);
        assert_eq!(
            fixture
                .node
                .0
                .blocking_write()
                .as_ref()
                .unwrap()
                .restart_password(),
            " password-a "
        );
        // A newly authenticated generation cannot adopt the previous installed
        // generation's restart password/profile merely because UUID is unchanged.
        tauri::async_runtime::block_on(login_impl(
            fixture.alice.clone(),
            " password-a ".into(),
            &fixture.app_state,
        ))
        .unwrap();
        assert!(
            invoke_auth(
                &fixture.webview,
                "adopt_linked_account",
                serde_json::json!({})
            )
            .is_err()
        );
        assert_eq!(
            crate::session_store::load(&fixture.alice).as_deref(),
            Some(" password-a ")
        );
        // Exercise cold saved-login restoration, including the raw node secret.
        logout_impl(&fixture.app_state).unwrap();
        let automatic = invoke_auth(&fixture.webview, "auto_login", serde_json::json!({})).unwrap();
        assert_eq!(automatic["username"], fixture.alice);
        wait_installed();
        assert_eq!(
            fixture
                .node
                .0
                .blocking_write()
                .as_ref()
                .unwrap()
                .restart_password(),
            " password-a "
        );
    }

    #[test]
    fn registered_adoption_restarts_runtime_for_current_session() {
        let fixture = AuthFixture::new("adopt-current");
        let lease = fixture.app_state.session().capture().unwrap();
        let original_device = fixture
            .node
            .0
            .blocking_write()
            .as_ref()
            .unwrap()
            .user_id()
            .to_owned();

        let intent = crate::config_store::account_path(
            fixture.root.path(),
            lease.owner(),
            "account-login-adoption.json",
        )
        .unwrap();
        let original_ticket = fixture.node.test_lifecycle_ticket();
        let adopt = || {
            invoke_auth(
                &fixture.webview,
                "adopt_linked_account",
                serde_json::json!({}),
            )
        };
        for invalid in ["{", r#"{"previous_account":"old","device":"device"}"#] {
            std::fs::write(&intent, invalid).unwrap();
            assert_eq!(adopt().unwrap_err()["kind"], "io");
            assert_eq!(fixture.node.test_lifecycle_ticket(), original_ticket);
        }
        std::fs::remove_file(intent).unwrap();
        adopt().unwrap();
        assert!(fixture.node.test_lifecycle_ticket() > original_ticket);
        assert!(fixture.node.test_installed_for(&lease));
        let runtime = fixture.node.0.blocking_write();
        assert_eq!(runtime.as_ref().unwrap().user_id(), original_device);
        assert_eq!(runtime.as_ref().unwrap().restart_password(), " password-a ");
    }

    #[test]
    fn startup_verification_cancel_preserves_saved_session_for_manual_recovery() {
        let fixture = AuthFixture::new("startup-cancel");
        logout_impl(&fixture.app_state).unwrap();
        fixture.settings.deactivate();
        fixture
            .app_state
            .app_lock()
            .set_identity_verifier(|| Err(CommandError::Authentication("cancelled".into())));
        assert_eq!(
            invoke_auth(&fixture.webview, "auto_login", serde_json::json!({})).unwrap(),
            serde_json::Value::Null
        );
        assert!(fixture.app_state.session().get().is_none());
        assert_eq!(
            fixture.settings.get().last_user.as_deref(),
            Some(fixture.alice.as_str())
        );
        assert!(crate::session_store::load(&fixture.alice).is_some());
    }

    #[test]
    fn startup_verification_off_stale_local_login_never_touches_keychain() {
        let fixture = AuthFixture::new("local-stale-startup");
        logout_impl(&fixture.app_state).unwrap();
        fixture.settings.deactivate();
        let mut settings = fixture.settings.get();
        settings.startup_verification = false;
        fixture.settings.set(settings);
        assert!(crate::session_store::save_with_policy(
            &fixture.alice,
            "obsolete",
            false
        ));
        fixture
            .app_state
            .app_lock()
            .set_identity_verifier(|| panic!("OFF startup asked for identity verification"));
        for operation in ["load", "save", "clear"] {
            crate::session_store::before_next_io(
                &fixture.alice,
                operation,
                Box::new(|| panic!("OFF startup accessed Keychain")),
            );
        }
        assert_eq!(
            invoke_auth(&fixture.webview, "auto_login", serde_json::json!({})).unwrap(),
            serde_json::Value::Null
        );
        assert!(fixture.settings.get().last_user.is_none());
        assert!(crate::session_store::load_with_policy(&fixture.alice, false).is_none());
        // Teardown legitimately cleans both providers; consume the native hooks.
        for operation in ["load", "save", "clear"] {
            crate::session_store::before_next_io(&fixture.alice, operation, Box::new(|| {}));
        }
    }

    #[test]
    fn saved_session_disabled_after_native_read_cannot_auto_login() {
        let fixture = AuthFixture::new("autologin-disabled-after-read");
        logout_impl(&fixture.app_state).unwrap();
        fixture.settings.deactivate();
        let generation = fixture.app_state.session().generation();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *fixture.app_state.auto_admission_gate.lock().unwrap() = Some((entered_tx, release_rx));
        let webview = fixture.webview.clone();
        let automatic =
            std::thread::spawn(move || invoke_auth(&webview, "auto_login", serde_json::json!({})));
        tauri::async_runtime::block_on(entered_rx).unwrap();
        invoke_auth(
            &fixture.webview,
            "set_app_settings",
            serde_json::json!({
                "settings": fixture.settings.get(), "patch": {"stay_signed_in": false}
            }),
        )
        .unwrap();
        assert_eq!(fixture.app_state.session().generation(), generation);
        release_tx.send(()).unwrap();
        assert_eq!(
            automatic.join().unwrap().unwrap(),
            serde_json::Value::Null,
            "withdrawn saved-login consent admitted an already-read credential"
        );
        assert!(fixture.app_state.session().get().is_none());
    }

    #[test]
    fn registered_stale_auto_login_success_cannot_resurrect_logout() {
        let fixture = AuthFixture::new("autoresurrection");
        logout_impl(&fixture.app_state).unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *fixture.app_state.auto_admission_gate.lock().unwrap() = Some((entered_tx, release_rx));
        let webview = fixture.webview.clone();
        let automatic =
            std::thread::spawn(move || invoke_auth(&webview, "auto_login", serde_json::json!({})));
        tauri::async_runtime::block_on(entered_rx).unwrap();
        // A cold resume may be superseded by a real login followed by logout.
        invoke_auth(
            &fixture.webview,
            "login",
            serde_json::json!({"username":fixture.alice,"password":" password-a "}),
        )
        .unwrap();
        invoke_auth(&fixture.webview, "logout", serde_json::json!({})).unwrap();
        let ticket = fixture.node.test_lifecycle_ticket();
        release_tx.send(()).unwrap();
        let result = automatic.join().unwrap().unwrap();
        assert_eq!(result, serde_json::Value::Null);
        assert!(fixture.app_state.session().get().is_none());
        assert!(crate::session_store::load(&fixture.alice).is_none());
        assert!(fixture.settings.get().last_user.is_none());
        assert!(fixture.node.0.blocking_write().is_none());
        assert_eq!(fixture.node.test_lifecycle_ticket(), ticket);
    }

    #[test]
    fn registered_stale_auto_login_failure_cannot_forget_replacement_owner() {
        let fixture = AuthFixture::new("autofailure");
        logout_impl(&fixture.app_state).unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
        let auth = fixture.app_state.auth_operation.blocking_lock();
        let webview = fixture.webview.clone();
        let automatic =
            std::thread::spawn(move || invoke_auth(&webview, "auto_login", serde_json::json!({})));
        AuthFixture::wait_phase(&entered_rx, "auto-login-entry");
        let (user, _, lease) = fixture
            .app_state
            .auth_service()
            .login_session(fixture.bob.clone(), "password-b".into())
            .unwrap();
        remember_login(
            fixture.webview.app_handle(),
            &fixture.app_state,
            &fixture.settings,
            &user,
            &lease,
            "password-b",
        )
        .unwrap();
        drop(auth);
        assert_eq!(automatic.join().unwrap().unwrap(), serde_json::Value::Null);
        assert_eq!(
            crate::session_store::load(&fixture.bob).as_deref(),
            Some("password-b")
        );
        assert_eq!(
            fixture.settings.get().last_user.as_deref(),
            Some(fixture.bob.as_str())
        );
    }

    #[test]
    fn registered_auto_login_completes_second_factor_without_reentering_password() {
        use mesh_talk_core::identity::account_security::{AccountSecurity, TotpEnrollment};
        use sha2::{Digest, Sha256};
        let fixture = AuthFixture::new("saved-code");
        let recovery = "fixture-recovery";
        let return_code = "fixture-return-recovery";
        fixture
            .app_state
            .auth_service()
            .identity_manager()
            .import_account_security(
                &fixture.alice,
                "password-a",
                0,
                AccountSecurity {
                    version: 1,
                    generation: 1,
                    totp: Some(TotpEnrollment {
                        secret: [1; 20],
                        recovery_hashes: [recovery, return_code]
                            .map(|code| Sha256::digest(code.as_bytes()).into())
                            .to_vec(),
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
        logout_impl(&fixture.app_state).unwrap();
        for (code, expected) in [(None, "TOTP_REQUIRED"), (Some("wrong"), "TOTP_INVALID")] {
            let error = invoke_auth(
                &fixture.webview,
                "auto_login",
                serde_json::json!({"showSavedLogin": true, "totp": code}),
            )
            .unwrap_err();
            assert_eq!(error["message"], expected);
            assert!(fixture.app_state.session().capture().is_err());
            assert_eq!(
                fixture.settings.get().last_user.as_deref(),
                Some(fixture.alice.as_str())
            );
        }
        let user = invoke_auth(
            &fixture.webview,
            "auto_login",
            serde_json::json!({"showSavedLogin": true, "totp": recovery}),
        )
        .unwrap();
        assert_eq!(user["username"], fixture.alice);
        let first_session = fixture.app_state.session().capture().unwrap();
        let invoke = |command, args| invoke_auth(&fixture.webview, command, args);
        invoke("logout", serde_json::json!({})).unwrap();
        let alternate = invoke(
            "login",
            serde_json::json!({"username":fixture.bob,"password":"password-b"}),
        )
        .unwrap();
        assert_ne!(alternate["user"]["id"], user["id"]);
        assert!(
            fixture
                .app_state
                .session()
                .matching(&first_session, |_| ())
                .is_err()
        );
        invoke("logout", serde_json::json!({})).unwrap();
        let return_to_first = |code| {
            invoke(
                "login",
                serde_json::json!({"username":fixture.alice,"password":"password-a","totp":code}),
            )
        };
        assert_eq!(
            return_to_first(recovery).unwrap_err()["message"],
            "TOTP_INVALID"
        );
        assert!(fixture.app_state.session().capture().is_err());
        let restored = return_to_first(return_code).unwrap();
        assert_eq!(restored["user"]["id"], user["id"]);
        assert!(
            fixture
                .app_state
                .session()
                .matching(&first_session, |_| ())
                .is_err()
        );
    }

    #[test]
    fn registered_genuine_stale_auto_login_secret_is_forgotten_without_a_session_change() {
        let fixture = AuthFixture::new("stalesecret");
        {
            let _auth = fixture.app_state.auth_operation.blocking_lock();
            logout_impl(&fixture.app_state).unwrap();
        }
        crate::session_store::save(&fixture.alice, "wrong-password");
        assert_eq!(
            invoke_auth(&fixture.webview, "auto_login", serde_json::json!({})).unwrap(),
            serde_json::Value::Null
        );
        assert!(fixture.settings.get().last_user.is_none());
        assert!(crate::session_store::load(&fixture.alice).is_none());
    }

    #[test]
    fn aborted_host_logout_retains_retirement_serialization() {
        // Private host boundary gate, not a blocked core writer. Core retirement
        // tests separately prove stop joins actual blocking producers.
        let fixture = AuthFixture::new("abortlogout");
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *fixture.app_state.logout_retirement_gate.lock().unwrap() = Some((entered_tx, release_rx));
        let handle = fixture.webview.app_handle().clone();
        let caller = tauri::async_runtime::spawn(async move {
            logout(
                handle.clone(),
                handle.state(),
                handle.state(),
                handle.state(),
            )
            .await
        });
        tauri::async_runtime::block_on(entered_rx).unwrap();
        assert!(fixture.node.0.blocking_write().is_none());
        caller.abort();
        assert!(tauri::async_runtime::block_on(caller).is_err());
        let signed_in = tauri::async_runtime::block_on(login_impl(
            fixture.alice.clone(),
            "password-a".into(),
            &fixture.app_state,
        ))
        .unwrap();
        let authority = RuntimeAuthority::request(
            fixture.app_state.session().clone(),
            signed_in.lease.clone(),
            fixture.node.clone(),
        )
        .unwrap();
        let serialization_retained = fixture.node.test_startup_gate().try_lock().is_err();
        let replacement = tauri::async_runtime::spawn(async move { authority.begin().await });
        let _ = release_tx.send(());
        let permit = tauri::async_runtime::block_on(replacement)
            .unwrap()
            .unwrap();
        // Only after retirement completes may the actual same-owner profile open.
        let reopened = tauri::async_runtime::block_on(mesh_talk_core::node::NodeRuntime::start(
            fixture.root.path(),
            signed_in.lease.owner(),
            "Alice",
            " password-a ",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        ))
        .unwrap();
        assert!(tauri::async_runtime::block_on(permit.install(reopened)));
        assert!(
            serialization_retained,
            "aborted caller released startup serialization before retirement completed"
        );
    }

    #[test]
    fn nickname_change_during_a_stalled_send_preserves_node_observations() {
        let fixture = AuthFixture::new("renamestalled");
        let admission = crate::runtime_admission::RuntimeAdmission::capture_current(
            &fixture.app_state,
            &fixture.node,
        )
        .unwrap();
        let observer = admission.clone();
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, blocked) = tokio::sync::oneshot::channel();
        let producer = tauri::async_runtime::spawn(admission.detached(move |_, _| {
            Box::pin(async move {
                entered.send(()).unwrap();
                blocked.await.unwrap();
                Ok(())
            })
        }));
        tauri::async_runtime::block_on(started).unwrap();
        let (phase, phases) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(phase);
        let webview = fixture.webview.clone();
        let (finished, result) = std::sync::mpsc::channel();
        let renaming = std::thread::spawn(move || {
            let value = invoke_auth(
                &webview,
                "rename_account",
                serde_json::json!({"newDisplayName":"New nickname"}),
            );
            finished.send(value).unwrap();
        });
        AuthFixture::wait_phase(&phases, "rename-published");
        let renamed_without_send = result.recv_timeout(std::time::Duration::from_secs(1));
        let observed = tauri::async_runtime::block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_millis(500),
                observer.with_runtime(|runtime| Ok(runtime.user_id().to_owned())),
            )
            .await
        });
        release.send(()).unwrap();
        tauri::async_runtime::block_on(producer).unwrap().unwrap();
        renaming.join().unwrap();
        assert!(
            renamed_without_send.is_ok_and(|result| result.is_ok()),
            "nickname changes must not wait behind an unrelated network producer"
        );
        assert!(
            observed.is_ok_and(|result| result.is_ok()),
            "a nickname update must not queue an exclusive lifecycle writer ahead of node reads"
        );
        assert_eq!(
            fixture
                .node
                .0
                .blocking_read()
                .as_ref()
                .unwrap()
                .display_name(),
            "New nickname"
        );
    }

    #[test]
    fn registered_concurrent_rename_uses_latest_published_name() {
        let fixture = AuthFixture::new("renameorder");
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *fixture.app_state.rename_hot_gate.lock().unwrap() = Some((entered_tx, release_rx));
        let webview = fixture.webview.clone();
        let first = std::thread::spawn(move || {
            invoke_auth(
                &webview,
                "rename_account",
                serde_json::json!({"newDisplayName":"First name"}),
            )
        });
        tauri::async_runtime::block_on(entered_rx).unwrap();
        invoke_auth(
            &fixture.webview,
            "rename_account",
            serde_json::json!({"newDisplayName":"Latest name"}),
        )
        .unwrap();
        release_tx.send(()).unwrap();
        first.join().unwrap().unwrap();
        assert_eq!(
            fixture.app_state.session().get().unwrap().user.display_name,
            "Latest name"
        );
        let identities = mesh_talk_core::identity::manager::IdentityManager::new(
            mesh_talk_core::storage::file_manager::FileManager::new(fixture.root.path().to_owned()),
        );
        assert_eq!(
            identities
                .authenticate_user(&fixture.alice, "password-a")
                .unwrap()
                .effective_display_name(),
            "Latest name"
        );
        assert_eq!(
            fixture
                .node
                .0
                .blocking_write()
                .as_ref()
                .unwrap()
                .display_name(),
            "Latest name"
        );
    }

    #[test]
    fn registered_delayed_rename_cannot_hot_rename_a_replacement_runtime() {
        let fixture = AuthFixture::new("rename");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
        let mut lifecycle = fixture.node.0.blocking_write();
        let webview = fixture.webview.clone();
        let rename = std::thread::spawn(move || {
            invoke_auth(
                &webview,
                "rename_account",
                serde_json::json!({"newDisplayName":"Alice renamed"}),
            )
        });
        AuthFixture::wait_phase(&entered_rx, "rename-published");
        assert_eq!(
            fixture.app_state.session().get().unwrap().user.display_name,
            "Alice renamed"
        );
        {
            let _auth = fixture.app_state.auth_operation.blocking_lock();
            logout_impl(&fixture.app_state).unwrap();
        }
        let bob = fixture.login_bob();
        let old = lifecycle.take().unwrap();
        tauri::async_runtime::block_on(old.stop());
        let replacement = tauri::async_runtime::block_on(mesh_talk_core::node::NodeRuntime::start(
            fixture.root.path(),
            bob.lease.owner(),
            "Bob",
            "password-b",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        ))
        .unwrap();
        *lifecycle = Some(replacement);
        drop(lifecycle);
        assert!(rename.join().unwrap().is_err());
        assert_eq!(
            fixture.app_state.session().get().unwrap().user.display_name,
            fixture.bob
        );
        assert_eq!(
            fixture
                .node
                .0
                .blocking_write()
                .as_ref()
                .unwrap()
                .display_name(),
            "Bob"
        );
        let identities = mesh_talk_core::identity::manager::IdentityManager::new(
            mesh_talk_core::storage::file_manager::FileManager::new(fixture.root.path().to_owned()),
        );
        assert_eq!(
            identities
                .authenticate_user(&fixture.alice, "password-a")
                .unwrap()
                .effective_display_name(),
            "Alice renamed"
        );
    }

    #[test]
    fn registered_queued_logout_rejects_entry_generation_and_preserves_new_saved_login() {
        let fixture = AuthFixture::new("queuedlogout");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
        let auth = fixture.app_state.auth_operation.blocking_lock();
        let webview = fixture.webview.clone();
        let logout =
            std::thread::spawn(move || invoke_auth(&webview, "logout", serde_json::json!({})));
        AuthFixture::wait_phase(&entered_rx, "logout-entry");
        logout_impl(&fixture.app_state).unwrap();
        // Already hold the same auth mutex; publish a real B service result
        // synchronously to create an exact queued-command generation boundary.
        let (user, _, lease) = fixture
            .app_state
            .auth_service()
            .login_session(fixture.bob.clone(), "password-b".into())
            .unwrap();
        remember_login(
            fixture.webview.app_handle(),
            &fixture.app_state,
            &fixture.settings,
            &user,
            &lease,
            "password-b",
        )
        .unwrap();
        drop(auth);
        assert!(logout.join().unwrap().is_err());
        assert_eq!(
            crate::session_store::load(&fixture.bob).as_deref(),
            Some("password-b")
        );
        assert_eq!(
            fixture.settings.get().last_user.as_deref(),
            Some(fixture.bob.as_str())
        );
        assert!(
            fixture.node.0.blocking_write().is_some(),
            "stale logout must not retire any runtime"
        );
    }

    #[test]
    fn registered_successful_logout_forgets_original_login_before_awaiting_runtime_retirement() {
        let fixture = AuthFixture::new("logout");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        *fixture.app_state.owner_command_captured.lock().unwrap() = Some(entered_tx);
        let startup = fixture.node.test_startup_gate().blocking_lock();
        let webview = fixture.webview.clone();
        let logout =
            std::thread::spawn(move || invoke_auth(&webview, "logout", serde_json::json!({})));
        AuthFixture::wait_phase(&entered_rx, "logout-published");
        assert!(fixture.app_state.session().get().is_none());
        assert!(crate::session_store::load(&fixture.alice).is_none());
        assert!(fixture.settings.get().last_user.is_none());
        let bob = fixture.login_bob();
        remember_login(
            fixture.webview.app_handle(),
            &fixture.app_state,
            &fixture.settings,
            &bob.user,
            &bob.lease,
            "password-b",
        )
        .unwrap();
        let _new_start = RuntimeAuthority::request(
            fixture.app_state.session().clone(),
            bob.lease,
            fixture.node.clone(),
        )
        .unwrap();
        drop(startup);
        assert_eq!(
            logout.join().unwrap().unwrap(),
            serde_json::json!({"success":true})
        );
        assert_eq!(
            crate::session_store::load(&fixture.bob).as_deref(),
            Some("password-b")
        );
        assert_eq!(
            fixture.settings.get().last_user.as_deref(),
            Some(fixture.bob.as_str())
        );
    }
    fn fixture_user(owner: &str) -> User {
        User {
            user_id: owner.into(),
            name: owner.into(),
            account_login_name: None,
            display_name: owner.into(),
            address: "fixture".into(),
            created_at: 0,
            last_seen: 0,
            is_online: true,
        }
    }

    #[test]
    fn stale_start_request_cannot_supersede_current_owner_or_callbacks() {
        let session = crate::state::SessionState::default();
        let node = crate::chat_commands::NodeState::empty();
        let old = session.publish("a".into(), fixture_user("alice"), "pw".into());
        let current = session.publish("b".into(), fixture_user("bob"), "pw".into());
        let valid = RuntimeAuthority::request(session.clone(), current, node.clone()).unwrap();
        let ticket = valid.ticket;
        assert!(RuntimeAuthority::request(session.clone(), old, node.clone()).is_err());
        assert_eq!(node.test_lifecycle_ticket(), ticket);
        let latest = RuntimeAuthority::request(session, valid.lease.clone(), node).unwrap();
        let mut callbacks = 0;
        for _ in 0..5 {
            assert!(valid.current(|_| callbacks += 1).is_err());
            latest.current(|_| callbacks += 1).unwrap();
        }
        assert_eq!(callbacks, 5);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn actual_prelaunch_guard_rejects_session_replacement_without_launching_producers() {
        for replacement_owner in ["bob", "alice"] {
            let root = tempfile::tempdir().unwrap();
            let session = crate::state::SessionState::default();
            let node = crate::chat_commands::NodeState::empty();
            let lease = session.publish("a".into(), fixture_user("alice"), "pw".into());
            let authority =
                RuntimeAuthority::request(session.clone(), lease, node.clone()).unwrap();
            let permit = authority.begin().await.unwrap();
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let directory = root.path().to_owned();
            let prepare = tokio::spawn(async move {
                mesh_talk_core::node::NodeRuntime::start_guarded(
                    &directory,
                    "alice",
                    "captured old name",
                    "pw",
                    0,
                    |_| {},
                    |_| {},
                    |_| {},
                    |_| {},
                    |_| {},
                    move |launch| {
                        entered_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        authority
                            .current(|info| launch(&info.user.display_name))
                            .map_err(|_| {
                                mesh_talk_core::node::RuntimeError::Io(std::io::Error::from(
                                    std::io::ErrorKind::PermissionDenied,
                                ))
                            })
                            .and_then(std::convert::identity)
                    },
                )
                .await
            });
            tokio::task::spawn_blocking(move || {
                entered_rx
                    // Native node preparation can exceed five seconds on a busy
                    // Windows runner. Wait for the actual launch boundary, while
                    // retaining a finite bound for a genuine startup deadlock.
                    .recv_timeout(std::time::Duration::from_secs(30))
                    .unwrap()
            })
            .await
            .unwrap();
            if replacement_owner == "alice" {
                // Supersede during the actual prepared initializer while keeping
                // the same Session owner AND generation, so only the ticket rejects it.
                RuntimeAuthority::request(
                    session.clone(),
                    session.capture().unwrap(),
                    node.clone(),
                )
                .unwrap();
            } else {
                session.publish("b".into(), fixture_user("bob"), "pw".into());
            }
            release_tx.send(()).unwrap();
            assert!(prepare.await.unwrap().is_err());
            assert!(node.0.write().await.is_none());
            drop(permit);
            assert!(node.test_startup_gate().try_lock().is_ok());
        }
    }

    async fn startup_endpoint_identity_reachable(
        port: u16,
        expected: &mesh_talk_core::identity::device::PublicIdentity,
    ) -> bool {
        use mesh_talk_core::transport::{SecureChannel, TransportError};
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let stream = match tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                .await
            {
                Ok(stream) => stream,
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
                    return false;
                }
                Err(error) => panic!("endpoint probe failed before identity verification: {error}"),
            };
            let caller = mesh_talk_core::identity::device::DeviceIdentity::generate();
            match SecureChannel::connect(stream, &caller, Some(expected)).await {
                Ok(_) => true,
                Err(TransportError::UnexpectedPeer) => false,
                Err(error) => panic!("endpoint probe failed without proving retirement: {error}"),
            }
        })
        .await
        .expect("endpoint identity probe timed out; runtime retirement is unproven")
    }

    #[tokio::test]
    async fn startup_endpoint_probe_distinguishes_a_reused_port_from_the_retired_identity() {
        use mesh_talk_core::identity::device::DeviceIdentity;
        use mesh_talk_core::transport::{SecureChannel, net::bind_dual_stack_listener};
        let retired = DeviceIdentity::generate().public();
        let original = bind_dual_stack_listener(0).await.unwrap();
        let port = original.local_addr().unwrap().port();
        drop(original);
        let replacement = bind_dual_stack_listener(port).await.unwrap();
        let replacement_identity = DeviceIdentity::generate();
        let responder = tokio::spawn(async move {
            // A raw TCP probe succeeds even though this is a different endpoint owner.
            let (raw, _) = replacement.accept().await.unwrap();
            drop(raw);
            let (stream, _) = replacement.accept().await.unwrap();
            let _ = SecureChannel::accept(stream, &replacement_identity).await;
        });
        let raw = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        drop(raw);
        assert!(!startup_endpoint_identity_reachable(port, &retired).await);
        responder.await.unwrap();
    }

    #[tokio::test]
    async fn actual_preinstall_rejection_stops_runtime_before_releasing_startup_serialization() {
        let root = tempfile::tempdir().unwrap();
        let session = crate::state::SessionState::default();
        let node = crate::chat_commands::NodeState::empty();
        let lease = session.publish("a".into(), fixture_user("alice"), "pw".into());
        let authority = RuntimeAuthority::request(session.clone(), lease, node.clone()).unwrap();
        let permit = authority.begin().await.unwrap();
        let runtime = mesh_talk_core::node::NodeRuntime::start_guarded(
            root.path(),
            "alice",
            "old",
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |launch| {
                authority
                    .current(|info| launch(&info.user.display_name))
                    .map_err(|_| {
                        mesh_talk_core::node::RuntimeError::Io(std::io::Error::from(
                            std::io::ErrorKind::PermissionDenied,
                        ))
                    })
                    .and_then(std::convert::identity)
            },
        )
        .await
        .unwrap();
        let port = runtime.listen_tcp_port();
        let expected = runtime.handle().signed_announce("fixture", port).public();
        assert!(startup_endpoint_identity_reachable(port, &expected).await);
        let guard = node.0.write().await;
        let (queued_tx, queued_rx) = tokio::sync::oneshot::channel();
        let install = tokio::spawn(async move {
            queued_tx.send(()).unwrap();
            permit.install(runtime).await
        });
        queued_rx.await.unwrap();
        assert!(node.test_startup_gate().try_lock().is_err());
        session.clear();
        session.publish("new-a".into(), fixture_user("alice"), "pw".into());
        drop(guard);
        assert!(!install.await.unwrap());
        assert!(node.test_startup_gate().try_lock().is_ok());
        assert!(node.0.write().await.is_none());
        assert!(!startup_endpoint_identity_reachable(port, &expected).await);
    }

    #[tokio::test]
    async fn replacement_begin_awaits_real_host_stop_and_latest_same_owner_ticket_wins() {
        let root = tempfile::tempdir().unwrap();
        let session = crate::state::SessionState::default();
        let node = crate::chat_commands::NodeState::empty();
        let lease = session.publish("a".into(), fixture_user("alice"), "pw".into());
        let old = mesh_talk_core::node::NodeRuntime::start(
            root.path(),
            "alice",
            "old",
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        )
        .await
        .unwrap();
        let port = old.listen_tcp_port();
        *node.0.write().await = Some(old);
        let stale =
            RuntimeAuthority::request(session.clone(), lease.clone(), node.clone()).unwrap();
        let latest = RuntimeAuthority::request(session.clone(), lease, node.clone()).unwrap();
        assert!(stale.begin().await.is_err());
        assert!(node.0.write().await.is_some());
        let mut permit = latest.begin().await.unwrap();
        // Actual production coordinator + actual NodeRuntime::stop. Core retirement
        // tests independently prove blocked writers drain inside that awaited stop.
        assert!(node.0.write().await.is_none());
        assert!(
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                .await
                .is_err()
        );
        // Match the production replacement path: the joined runtime's storage
        // handoff remains exclusive until the startup permit releases it.
        drop(permit.take_retired());
        session.set_display_name("renamed during preparation".into());
        let runtime = mesh_talk_core::node::NodeRuntime::start_guarded(
            root.path(),
            "alice",
            &permit.display_name,
            "pw",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |launch| {
                latest
                    .current(|info| launch(&info.user.display_name))
                    .map_err(|_| {
                        mesh_talk_core::node::RuntimeError::Io(std::io::Error::from(
                            std::io::ErrorKind::PermissionDenied,
                        ))
                    })
                    .and_then(std::convert::identity)
            },
        )
        .await
        .unwrap();
        assert_eq!(runtime.display_name(), "renamed during preparation");
        session.set_display_name("renamed before install".into());
        assert!(permit.install(runtime).await);
        assert_eq!(
            node.0.write().await.as_ref().unwrap().display_name(),
            "renamed before install"
        );
        let runtime = node.0.write().await.take().unwrap();
        runtime.stop().await;
    }
    #[test]
    fn startup_error_redacts_account_paths_but_keeps_failure_context() {
        use mesh_talk_core::node::RuntimeError;
        use mesh_talk_core::storage::errors::StorageError;

        let account_id = "d86128de-1a5a-4449-b5cc-fb3c82aa49f8";
        let error = RuntimeError::Open(
            StorageError::DirectoryCreationFailed(
                format!("/data/accounts/{account_id}/nested/{account_id}").into(),
            )
            .into(),
        );
        let diagnostic = super::node_start_error_for_log(&error, account_id);
        assert!(!diagnostic.contains(account_id));
        assert!(diagnostic.contains("Failed to create directory"));
        assert!(diagnostic.contains("/data/accounts/[account]/nested/[account]"));
    }

    #[test]
    fn startup_error_preserves_unrelated_errors_and_handles_an_empty_identifier() {
        let error = mesh_talk_core::node::RuntimeError::Io(std::io::Error::from(
            std::io::ErrorKind::AddrInUse,
        ));
        assert_eq!(
            super::node_start_error_for_log(&error, "an-account"),
            error.to_string()
        );
        assert_eq!(
            super::node_start_error_for_log(&error, ""),
            error.to_string()
        );
    }

    #[test]
    fn startup_error_redacts_account_identifiers_in_windows_io_messages() {
        let account_id = "d86128de-1a5a-4449-b5cc-fb3c82aa49f8";
        let error = mesh_talk_core::node::RuntimeError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(r"access denied: C:\data\accounts\{account_id}\identity.keystore"),
        ));
        let diagnostic = super::node_start_error_for_log(&error, account_id);
        assert!(!diagnostic.contains(account_id));
        assert!(diagnostic.contains("access denied"));
        assert!(diagnostic.contains(r"C:\data\accounts\[account]\identity.keystore"));
    }

    use super::*;

    // The frontend (frontend/src/lib/error.ts) hard-depends on this exact shape:
    // `{ "kind": <snake_case>, "message": <string> }`. Pin it so a stray serde attr change
    // breaks the build here rather than silently breaking the UI's error branching.
    #[test]
    fn command_error_serializes_as_tagged_kind_message() {
        let cases = [
            (
                CommandError::HistoryPending("pending".into()),
                "history-pending",
            ),
            (CommandError::PeerUnknown("p".into()), "peer-unknown"),
            (
                CommandError::RelayUnreachable("r".into()),
                "relay-unreachable",
            ),
            (
                mesh_talk_core::node::NodeError::CallRouteUnavailable.into(),
                "relay-unreachable",
            ),
            (CommandError::Crypto("c".into()), "crypto"),
            (CommandError::Auth("a".into()), "auth"),
            (
                CommandError::Authorization("denied".into()),
                "authorization",
            ),
            (CommandError::StorageFull("full".into()), "storage-full"),
            (CommandError::Io("io".into()), "io"),
            (CommandError::NotStarted("ns".into()), "not-started"),
            (CommandError::InvalidInput("bad".into()), "invalid-input"),
            (CommandError::Internal("down".into()), "internal"),
        ];
        for (err, kind) in cases {
            let v = serde_json::to_value(&err).unwrap();
            assert_eq!(v["kind"], kind, "kind tag for {err:?}");
            assert!(v["message"].is_string(), "message is a string for {err:?}");
        }
    }

    #[test]
    fn device_link_errors_preserve_the_stage_and_diagnostic_in_ipc() {
        use mesh_talk_core::node::{LinkingError, NodeError};
        use mesh_talk_core::transport::TransportError;
        let cases = [
            (LinkingError::NoDirectRoute, "link-no-direct-route"),
            (
                LinkingError::Connection(TransportError::Io(
                    std::io::ErrorKind::ConnectionRefused.into(),
                )),
                "link-connection",
            ),
            (LinkingError::ResponseTimeout, "link-timeout"),
            (LinkingError::Closed, "link-rejected"),
            (LinkingError::UpgradeRequired, "link-upgrade-required"),
            (LinkingError::InvalidResponse, "link-protocol"),
            (
                LinkingError::Protocol(TransportError::FrameTooLarge(100_000)),
                "link-protocol",
            ),
        ];
        for (error, kind) in cases {
            let expected = NodeError::Linking(error);
            let message = expected.to_string();
            let value = serde_json::to_value(CommandError::from(expected)).unwrap();
            assert_eq!(value["kind"], kind);
            assert_eq!(value["message"], message);
        }
    }

    // The legacy constructors (Validation/Authentication/Service) keep many call sites
    // unchanged while routing to the new granular kinds.
    #[test]
    fn legacy_constructors_map_to_new_kinds() {
        assert_eq!(
            serde_json::to_value(CommandError::Validation("x".into())).unwrap()["kind"],
            "invalid-input"
        );
        assert_eq!(
            serde_json::to_value(CommandError::Authentication("x".into())).unwrap()["kind"],
            "auth"
        );
        assert_eq!(
            serde_json::to_value(CommandError::Service("x".into())).unwrap()["kind"],
            "internal"
        );
    }
}
