//! Private desktop account sign-in synchronization. Public profiles never carry credentials.
use crate::{
    chat_commands::{NodeState, RuntimeAuthority},
    commands::CommandError,
    runtime_admission::RuntimeAdmission,
    state::AppState,
};
use mesh_talk_core::{
    identity::errors::IdentityError,
    node::{AccountAccessSnapshot, NodeError, NodeRuntime, SyncCategory},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::{Emitter, Manager};
use zeroize::{Zeroize, Zeroizing};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccountLogin {
    version: u8,
    pub(crate) login_name: String,
    pub(crate) password: String,
    /// Explicit source consent to enable all five categories once for this revision.
    #[serde(default)]
    pub(crate) sync_all: bool,
    #[serde(default)]
    pub(crate) security: Option<mesh_talk_core::identity::account_security::AccountSecurityPolicy>,
}
impl Drop for AccountLogin {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}
impl AccountLogin {
    pub(crate) fn decode(snapshot: &AccountAccessSnapshot) -> Result<Self, CommandError> {
        let value: Self = serde_json::from_slice(snapshot.payload())
            .map_err(|_| CommandError::Validation("Invalid private account login record".into()))?;
        if value.version != 1
            || !mesh_talk_core::identity::user::User::validate_username(&value.login_name)
            || value.password.trim().is_empty()
        {
            return Err(CommandError::Validation(
                "Unsupported private account login record".into(),
            ));
        }
        if let Some(policy) = &value.security {
            policy
                .validate()
                .map_err(|e| CommandError::Validation(e.into()))?;
        }
        Ok(value)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Applied {
    account_id: String,
    revision: u64,
}

/// Only for a verified, unpublished profile whose canonical envelope and local
/// policy have already been installed. Publication commits this marker with both.
pub(crate) fn stage_applied_login(
    directory: &Path,
    snapshot: &AccountAccessSnapshot,
) -> Result<(), CommandError> {
    crate::config_store::write_account(
        &directory.join("account-login-applied.json"),
        &Applied {
            account_id: snapshot.account_id(),
            revision: snapshot.revision(),
        },
    )
}

#[derive(Serialize)]
pub struct AccountLoginSyncStatus {
    pub account_id: String,
    pub available_revision: Option<u64>,
    pub applied_revision: Option<u64>,
    pub devices: Vec<mesh_talk_core::node::AccountAccessSyncStatus>,
}

pub(crate) fn sync_status(
    root: &Path,
    owner: &str,
    runtime: &NodeRuntime,
) -> Result<AccountLoginSyncStatus, CommandError> {
    let stamp: Applied =
        crate::config_store::read_account(&path(root, owner, "account-login-applied.json")?)?;
    let account_id = runtime.account_id();
    Ok(AccountLoginSyncStatus {
        available_revision: runtime
            .handle()
            .account_access_snapshot()
            .map(|snapshot| snapshot.revision()),
        applied_revision: (stamp.account_id == account_id && stamp.revision > 0)
            .then_some(stamp.revision),
        devices: runtime.handle().account_access_sync_status(),
        account_id: account_id.into(),
    })
}
#[derive(Default, Serialize, Deserialize)]
struct Adoption {
    previous_account: String,
    next_account: String,
    device: String,
    #[serde(default)]
    policy: Option<mesh_talk_core::node::DeviceSyncPolicy>,
}

/// Older pairing flows leave no intent. A present but unreadable record must
/// never downgrade a shared-login transition to that compatibility path.
pub(super) async fn adoption_target(
    root: &Path,
    owner: &str,
) -> Result<Option<String>, CommandError> {
    let path = path(root, owner, "account-login-adoption.json")?;
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(CommandError::Io(format!(
                "Unable to read linked-account adoption record: {}",
                error.kind()
            )));
        }
    };
    let record: Adoption = serde_json::from_slice(&bytes)
        .map_err(|_| CommandError::Io("Invalid linked-account adoption record".into()))?;
    if record.next_account.trim().is_empty()
        || record.previous_account.trim().is_empty()
        || record.device.trim().is_empty()
    {
        return Err(CommandError::Io(
            "Invalid linked-account adoption record".into(),
        ));
    }
    Ok(Some(record.next_account))
}

fn path(root: &Path, owner: &str, filename: &str) -> Result<PathBuf, CommandError> {
    crate::config_store::account_path(root, owner, filename)
        .ok_or_else(|| CommandError::Authorization("Invalid local storage owner".into()))
}

/// Explicit source action only. Joining startup must never publish its former credentials.
pub(crate) fn initialize_source(
    app: &AppState,
    admission: &RuntimeAdmission,
    runtime: &NodeRuntime,
) -> Result<(), CommandError> {
    runtime
        .handle()
        .authorize_legacy_channel_migration_if(|commit| admission.authorize_accept(runtime, commit))
        .map_err(CommandError::from)?;
    let policy = runtime.handle().device_sync_policy();
    let sync_all = policy.history
        && policy.attachments
        && policy.profile
        && policy.appearance
        && policy.contacts;
    let info = app
        .session()
        .matching(admission.lease(), |info| info.clone())
        .map_err(CommandError::Authorization)?;
    let security = app
        .auth_service()
        .identity_manager()
        .export_account_security(&info.user.name, &info.password)
        .map_err(|e| CommandError::Service(e.to_string()))?
        .into_policy();
    let mut value = if let Some(snapshot) = runtime.handle().account_access_snapshot() {
        if snapshot.account_id() != runtime.account_id() {
            return Err(CommandError::Authorization(
                "Security source account mismatch".into(),
            ));
        }
        let value = AccountLogin::decode(&snapshot)?;
        if let Some(published) = &value.security
            && (published.generation > security.generation
                || (published.generation == security.generation
                    && serde_json::to_vec(published).ok() != serde_json::to_vec(&security).ok()))
        {
            return Err(CommandError::Service(
                "Conflicting or newer published security policy".into(),
            ));
        }
        if value.sync_all == sync_all
            && serde_json::to_vec(&value.security).ok() == serde_json::to_vec(&Some(&security)).ok()
        {
            return Ok(());
        }
        // A device preparing a code may still have stale local credentials.
        // Only its explicitly selected sync intent can update a proven record.
        value
    } else {
        let info = app
            .session()
            .matching(admission.lease(), |info| info.clone())
            .map_err(CommandError::Authorization)?;
        AccountLogin {
            version: 1,
            login_name: info.user.login_name().into(),
            password: info.account_login_password.clone(),
            sync_all,
            security: None,
        }
    };
    value.sync_all = sync_all;
    value.security = Some(security);
    let bytes = Zeroizing::new(
        serde_json::to_vec(&value)
            .map_err(|_| CommandError::Internal("Unable to prepare account login".into()))?,
    );
    runtime
        .handle()
        .publish_account_access_if(bytes.to_vec(), |commit| {
            admission.authorize_accept(runtime, commit)
        })
        .map_err(CommandError::from)?;
    Ok(())
}

/// Runs before target key adoption. Only metadata is written; no secret leaves encrypted stores.
pub(crate) fn preflight(
    root: &Path,
    app: &AppState,
    admission: &RuntimeAdmission,
    runtime: &NodeRuntime,
    snapshot: &AccountAccessSnapshot,
) -> Result<(), NodeError> {
    let value = AccountLogin::decode(snapshot)
        .map_err(|_| NodeError::InvalidInput("Invalid account login record".into()))?;
    let info = app
        .session()
        .matching(admission.lease(), |info| info.clone())
        .map_err(NodeError::Authorization)?;
    app.auth_service().identity_manager().validate_account_login_name(&info.user.name, &value.login_name)
        .map_err(|_| NodeError::InvalidInput("The source login name already belongs to another local user; no account was replaced".into()))?;
    let policy = runtime.handle().device_sync_policy();
    admission
        .checked(runtime, || {
            let adoption_path = path(
                root,
                admission.lease().owner(),
                "account-login-adoption.json",
            )?;
            crate::config_store::read_account::<Adoption>(&adoption_path)?;
            crate::config_store::write_account(
                &adoption_path,
                &Adoption {
                    previous_account: runtime.account_id().into(),
                    next_account: snapshot.account_id(),
                    device: runtime.user_id().into(),
                    policy: Some(policy),
                },
            )
        })
        .map_err(|error| NodeError::Authorization(error.to_string()))
}

fn install(
    root: &Path,
    app: &AppState,
    admission: &RuntimeAdmission,
    runtime: &NodeRuntime,
    snapshot: &AccountAccessSnapshot,
) -> Result<Option<(crate::services::user::User, String)>, CommandError> {
    install_with_policy(
        root,
        app,
        admission,
        runtime,
        snapshot,
        |category, enabled| {
            admission.checked(runtime, || {
                runtime
                    .handle()
                    .set_device_sync_category(category, enabled)
                    .map_err(CommandError::from)
            })
        },
    )
}

fn install_with_policy(
    root: &Path,
    app: &AppState,
    admission: &RuntimeAdmission,
    runtime: &NodeRuntime,
    snapshot: &AccountAccessSnapshot,
    mut set_category: impl FnMut(SyncCategory, bool) -> Result<(), CommandError>,
) -> Result<Option<(crate::services::user::User, String)>, CommandError> {
    if snapshot.account_id() != runtime.account_id() {
        return Err(CommandError::Authorization(
            "Account login belongs to another account".into(),
        ));
    }
    let mut value = AccountLogin::decode(snapshot)?;
    let stamp_path = path(
        root,
        admission.lease().owner(),
        "account-login-applied.json",
    )?;
    let info = app
        .session()
        .matching(admission.lease(), |info| info.clone())
        .map_err(CommandError::Authorization)?;
    let applied: Applied = crate::config_store::read_account(&stamp_path)?;
    if applied.account_id == runtime.account_id()
        && applied.revision == snapshot.revision()
        && info.user.login_name() == value.login_name
        && info.account_login_password == value.password
    {
        return Ok(None);
    }
    let manager = app.auth_service().identity_manager();
    let security_lock_revision = app.app_lock().authorization_revision()?;
    let authorize = |commit: &mut dyn FnMut() -> Result<(), IdentityError>| {
        admission
            .checked_at_lock_revision(runtime, security_lock_revision, || Ok(commit()))
            .map_err(|_| IdentityError::StorageError("Account login session replaced".into()))?
    };
    let adoption_path = path(
        root,
        admission.lease().owner(),
        "account-login-adoption.json",
    )?;
    let adoption: Adoption = crate::config_store::read_account(&adoption_path)?;
    // Default installation refuses an envelope bound to a different account.
    // Only an explicit, device-bound adoption permits that particular transition.
    let outcome = manager.install_account_login_if(
        &info.user.name,
        &info.password,
        &info.node_storage_password,
        runtime.account_id(),
        &value.login_name,
        &value.password,
        authorize,
    );
    if outcome.is_err()
        && adoption.next_account == runtime.account_id()
        && adoption.device == runtime.user_id()
        && adoption.previous_account != adoption.next_account
    {
        manager
            .install_account_login_for_adoption_if(
                &info.user.name,
                &info.password,
                &info.node_storage_password,
                runtime.account_id(),
                &value.login_name,
                &value.password,
                &adoption.previous_account,
                authorize,
            )
            .map_err(|_| {
                CommandError::Service(
                    "Unable to apply shared account login; existing local data was preserved"
                        .into(),
                )
            })?;
    } else {
        outcome.map_err(|_| {
            CommandError::Service(
                "Unable to apply shared account login; existing local data was preserved".into(),
            )
        })?;
    }
    if let Some(policy) = value.security.take() {
        (|| {
            let current = manager
                .export_account_security(&info.user.name, &info.password)
                .map_err(|e| CommandError::Service(e.to_string()))?;
            let local = serde_json::to_vec(&current.into_policy())
                .map_err(|e| CommandError::Internal(e.to_string()))?;
            let incoming =
                serde_json::to_vec(&policy).map_err(|e| CommandError::Internal(e.to_string()))?;
            let current = manager
                .export_account_security(&info.user.name, &info.password)
                .map_err(|e| CommandError::Service(e.to_string()))?;
            if policy.generation == current.generation {
                if local != incoming {
                    return Err(CommandError::Service(
                        "Conflicting account security policy".into(),
                    ));
                }
            } else {
                manager
                    .import_account_security_if(
                        &info.user.name,
                        &info.password,
                        current.generation,
                        policy.into_state(),
                        authorize,
                    )
                    .map_err(|e| CommandError::Service(e.to_string()))?;
            }
            Ok::<(), CommandError>(())
        })()?;
    }
    let user = admission.update_session(runtime, |current| {
        // The namespace lock has been released before reentering session authority.
        current.user.account_login_name = Some(value.login_name.clone());
        current.account_login_password = value.password.clone();
        Ok(current.user.clone())
    })?;
    // The stamp commits only after every selected policy write succeeds. A
    // partial failure retries this revision; an applied revision never enforces
    // policy again, so later manual opt-outs remain local choices.
    let selected_policy = (adoption.next_account == runtime.account_id()
        && adoption.device == runtime.user_id())
    .then_some(adoption.policy)
    .flatten();
    if selected_policy.is_some() || value.sync_all {
        for category in [
            SyncCategory::History,
            SyncCategory::Attachments,
            SyncCategory::Profile,
            SyncCategory::Appearance,
            SyncCategory::Contacts,
        ] {
            set_category(
                category,
                selected_policy.is_none_or(|policy| policy.enabled(category)),
            )?;
        }
    }
    admission.checked(runtime, || {
        crate::config_store::write_account(
            &stamp_path,
            &Applied {
                account_id: runtime.account_id().into(),
                revision: snapshot.revision(),
            },
        )?;
        if adoption.next_account == runtime.account_id() && adoption.device == runtime.user_id() {
            let _ = std::fs::remove_file(&adoption_path);
        }
        Ok(())
    })?;
    Ok(Some((user, info.user.login_name().into())))
}

/// Retains auth serialization and runtime lifecycle through blocking KDF and atomic publication.
pub(crate) async fn apply_current<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    root: PathBuf,
    app: AppState,
    node: NodeState,
    admission: RuntimeAdmission,
) -> Result<(), CommandError> {
    apply_cancellable(handle, root, app, node, admission, None).await
}

async fn apply_cancellable<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    root: PathBuf,
    app: AppState,
    node: NodeState,
    admission: RuntimeAdmission,
    mut stopping: Option<&mut tokio::sync::oneshot::Receiver<()>>,
) -> Result<(), CommandError> {
    let (auth, guard) = {
        let acquire = async {
            let auth = app.auth_operation.clone().lock_owned().await;
            let guard = node.0.clone().read_owned().await;
            (auth, guard)
        };
        if let Some(stopping) = stopping.as_deref_mut() {
            tokio::select! { _ = stopping => return Ok(()), guards = acquire => guards }
        } else {
            acquire.await
        }
    };
    let worker = tokio::task::spawn_blocking(move || {
        let _auth = auth;
        let runtime = guard.as_ref().ok_or_else(CommandError::not_started)?;
        let lock_revision = app.app_lock().authorization_revision()?;
        admission.checked_at_lock_revision(runtime, lock_revision, || Ok(()))?;
        let Some(snapshot) = runtime.handle().account_access_snapshot() else {
            return Ok(());
        };
        if let Some((user, previous_login)) = install(&root, &app, &admission, runtime, &snapshot)?
        {
            let password = app
                .session()
                .matching(admission.lease(), |info| {
                    info.account_login_password.clone()
                })
                .map_err(CommandError::Authorization)?;
            let account_id = runtime.account_id().to_owned();
            let device_id = runtime.user_id().to_owned();
            let installed = std::sync::Arc::downgrade(&runtime.handle());
            // All runtime/profile writes are complete. An uncancellable OS
            // credential call owns auth ordering, but must not retain retirement.
            drop(guard);
            let authorize = |commit: &mut dyn FnMut() -> Result<(), CommandError>| {
                let guard = node.0.blocking_read();
                let runtime = guard.as_ref().ok_or_else(CommandError::not_started)?;
                if !installed.ptr_eq(&std::sync::Arc::downgrade(&runtime.handle())) {
                    return Err(CommandError::Authorization(
                        "Account login runtime replaced".into(),
                    ));
                }
                admission.checked_at_lock_revision(runtime, lock_revision, commit)
            };
            let saved_session = handle
                .try_state::<crate::settings::SettingsState>()
                .map(|settings| {
                    let status = crate::commands::persist_saved_login_checked(
                        &handle, &settings, &user, &password, authorize,
                    );
                    if previous_login != user.login_name() {
                        crate::session_store::clear_with_policy(
                            &previous_login,
                            settings.get().startup_verification,
                        )
                        .map_err(CommandError::Io)?;
                    }
                    status
                })
                .transpose()?;
            authorize(&mut || {
                let _ = handle.emit(
                    "account-profile-changed",
                    serde_json::json!({
                    "user": crate::commands::UserInfo::from(user.clone()), "account_id": account_id,
                    "device_id": device_id, "saved_session": saved_session }),
                );
                Ok(())
            })?;
        }
        Ok(())
    });
    // Dropping a JoinHandle leaves its blocking worker owned. Retirement may
    // stop this graceful observer once profile writes release the runtime guard;
    // native credential completion retains auth ordering and rechecks authority.
    let outcome = if let Some(stopping) = stopping {
        tokio::select! { _ = stopping => return Ok(()), outcome = worker => outcome }
    } else {
        worker.await
    };
    outcome.map_err(|_| CommandError::Internal("Account login application interrupted".into()))?
}

pub(crate) async fn reconcile<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    root: PathBuf,
    authority: RuntimeAuthority,
    app: AppState,
    node: NodeState,
    stopping: tokio::sync::oneshot::Receiver<()>,
) {
    reconcile_inner(
        handle,
        root,
        authority,
        app,
        node,
        stopping,
        #[cfg(test)]
        None,
    )
    .await;
}

async fn reconcile_inner<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    root: PathBuf,
    authority: RuntimeAuthority,
    app: AppState,
    node: NodeState,
    mut stopping: tokio::sync::oneshot::Receiver<()>,
    #[cfg(test)] completed: Option<tokio::sync::mpsc::UnboundedSender<()>>,
) {
    // Subscribe before initial observation. The source owns durable revisions;
    // this receiver only schedules fresh admission/application, never grants it.
    let mut changes = {
        let guard = tokio::select! {
            _ = &mut stopping => return,
            guard = node.0.read() => guard,
        };
        let Some(runtime) = guard.as_ref() else {
            return;
        };
        runtime.handle().subscribe_account_access()
    };
    let mut deadline = tokio::time::Instant::now();
    loop {
        tokio::select! {
            _ = &mut stopping => return,
            _ = tokio::time::sleep_until(deadline) => {},
            changed = changes.changed() => {
                if changed.is_err() { return; }
            },
        }
        // A source update while application waits/runs must retain one follow-up.
        // No watch borrow or business guard survives this statement.
        drop(changes.borrow_and_update());
        if authority.current(|_| ()).is_err() {
            return;
        }
        // Pending/locked/error work retains its short recovery deadline even
        // after acknowledging the event; a settled owner uses sparse repair.
        deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        let Ok(admission) = RuntimeAdmission::capture_lease(&app, &node, &authority.lease) else {
            #[cfg(test)]
            if let Some(completed) = &completed {
                let _ = completed.send(());
            }
            continue;
        };
        // Profile writes retain retirement; native credential I/O retains auth
        // ordering independently after the profile commit has finished.
        let outcome = apply_cancellable(
            handle.clone(),
            root.clone(),
            app.clone(),
            node.clone(),
            admission,
            Some(&mut stopping),
        )
        .await;
        match outcome {
            Ok(()) => {
                deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(300);
            }
            Err(error) => {
                deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
                log::warn!("Shared account login reconciliation failed: {error}");
            }
        }
        #[cfg(test)]
        if let Some(completed) = &completed {
            let _ = completed.send(());
        }
        if !matches!(
            stopping.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ) {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
