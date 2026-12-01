//! Host session transition after device linking persists a new account secret.

use crate::chat_commands::NodeState;
use crate::commands::CommandError;
use crate::runtime_bootstrap::spawn_node_runtime;
use crate::state::AppState;
use tokio::time::{Duration, Instant};

/// Restart the installed runtime under the current session so it reloads the
/// linked account keystore and re-advertises. Startup remains serialized by
/// `RuntimeAuthority`; a replaced session cannot use the previous password.
pub(crate) async fn adopt_linked_account<R: tauri::Runtime>(
    app_handle: tauri::AppHandle<R>,
    app_state: &AppState,
    node_state: &NodeState,
) -> Result<(), CommandError> {
    let deadline = Instant::now() + Duration::from_secs(90);
    let lease = app_state
        .session()
        .capture()
        .map_err(CommandError::Authentication)?;
    let mut session_changes = app_state.session().subscribe_changes();
    app_state
        .session()
        .matching(&lease, |_| ())
        .map_err(CommandError::Authorization)?;
    let root = crate::recovery::data_root(node_state);
    let prepare = async {
        let password = {
            let guard = node_state.0.read().await;
            app_state
                .session()
                .matching(&lease, |_| {
                    node_state.check_installation(&lease)?;
                    guard
                        .as_ref()
                        .filter(|runtime| runtime.host_account_id() == Some(lease.owner()))
                        .map(|runtime| runtime.restart_password().to_string())
                        .ok_or_else(CommandError::not_started)
                })
                .map_err(CommandError::Authentication)??
        };
        let expected = crate::shared_account_login::adoption_target(&root, lease.owner()).await?;
        Ok::<_, CommandError>((password, expected))
    };
    let preparation_timeout =
        || CommandError::Service("Linked account setup timed out before runtime restart".into());
    let (password, expected) = tokio::select! {
        biased;
        _ = session_changes.changed() => return Err(CommandError::Authorization("session replaced".into())),
        _ = tokio::time::sleep_until(deadline) => return Err(preparation_timeout()),
        result = prepare => result?,
    };
    if Instant::now() >= deadline {
        return Err(preparation_timeout());
    }
    let startup = spawn_node_runtime(
        app_handle.clone(),
        lease.clone(),
        password,
        node_state.clone(),
        app_state.session().clone(),
    )
    .ok_or_else(|| CommandError::Authorization("session replaced".into()))?;
    let installation = startup.subscribe_installation()?;
    let apply = async {
        if let Some(expected) = expected {
            let admission = crate::runtime_admission::RuntimeAdmission::for_startup(
                app_state, node_state, &startup,
            )?;

            wait_for_account_access(node_state, &admission, &expected).await?;
            crate::shared_account_login::apply_current(
                app_handle,
                root,
                app_state.clone(),
                node_state.clone(),
                admission,
            )
            .await?;
        }
        Ok(())
    };
    wait_for_adoption(deadline, installation, session_changes, apply).await
}

pub(super) async fn wait_for_account_access(
    node: &NodeState,
    admission: &crate::runtime_admission::RuntimeAdmission,
    expected: &str,
) -> Result<(), CommandError> {
    let mut access = {
        let guard = node.0.read().await;
        let runtime = guard.as_ref().ok_or_else(CommandError::not_started)?;
        admission.checked(runtime, || {
            if runtime.account_id() != expected {
                return Err(CommandError::Authorization(
                    "Linked account identity mismatch".into(),
                ));
            }
            Ok(runtime.handle().subscribe_account_access())
        })?
    };
    // Core seeds this watch from storage and publishes every committed update.
    access
        .wait_for(|value| value.is_some())
        .await
        .map(|_| ())
        .map_err(|_| CommandError::Authorization("Linked account runtime retired".into()))
}

pub(super) async fn wait_for_adoption(
    deadline: Instant,
    mut installation: tokio::sync::watch::Receiver<crate::chat_commands::StartupIdentity>,
    mut session_changes: tokio::sync::watch::Receiver<()>,
    apply: impl std::future::Future<Output = Result<(), CommandError>>,
) -> Result<(), CommandError> {
    let wait = async {
        let installed = installation
            .wait_for(|identity| identity.installation_result().is_some())
            .await
            .map_err(|_| CommandError::Authorization("startup superseded".into()))?
            .installation_result();
        if installed != Some(true) {
            return Err(CommandError::Service(
                "Linked account runtime failed to start".into(),
            ));
        }

        tokio::select! {
            biased;
            _ = installation.changed() => Err(CommandError::Authorization("startup superseded".into())),
            result = apply => result,
        }
    };
    tokio::select! {
        biased;
        _ = session_changes.changed() => Err(CommandError::Authorization("session replaced".into())),
        _ = tokio::time::sleep_until(deadline) => Err(CommandError::Service(
            "Account adopted; applying its shared login is still pending. Keep this app open".into(),
        )),
        result = wait => result,
    }
}
