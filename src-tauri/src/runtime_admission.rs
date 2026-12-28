//! Host authority for work against the installed participant runtime.
//!
//! Capture a session lease at command entry. Synchronous operations hold its
//! matching guard through the operation; asynchronous producers supply the
//! authorization callback at their actual core commit seam. Checking a lease
//! after a future completes does not prevent that future's side effects.
use crate::{
    chat_commands::NodeState,
    commands::CommandError,
    state::{AppState, SessionLease},
};
use mesh_talk_core::node::{NodeError, NodeRuntime};
use std::{future::Future, io, pin::Pin, sync::Arc};

type AdmissionFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, CommandError>> + Send + 'a>>;

/// The owner captured at IPC entry, together with the only authority allowed to
/// run synchronous producers against the installed runtime. Detached operations
/// retain a shared lifecycle guard even if the caller cancels its IPC future.
/// A slow network producer must not exclude observations or unrelated sends;
/// replacing the runtime still waits for every admitted operation to finish.
#[derive(Clone)]
pub(crate) struct RuntimeAdmission {
    app: AppState,
    node: NodeState,
    lease: SessionLease,
    startup_ticket: Option<u64>,
    feature: Option<tokio::sync::watch::Receiver<bool>>,
    sensitive: Option<crate::app_lock::SensitiveAction>,
}

impl RuntimeAdmission {
    pub(crate) fn capture(
        app: &AppState,
        node: &NodeState,
        owner: &str,
    ) -> Result<Self, CommandError> {
        Self::capture_for(app, node, Some(owner))
    }

    /// Capture at command entry, before waiting for the installed runtime.
    /// Legacy payloads do not identify an earlier frontend session; this lease
    /// authorizes only the host session in which the command starts execution.
    pub(crate) fn capture_current(app: &AppState, node: &NodeState) -> Result<Self, CommandError> {
        Self::capture_for(app, node, None)
    }

    /// Reuse the exact startup session of a long-lived local integration host.
    /// Never substitute a newer session, even when the owner has not changed.
    pub(crate) fn capture_lease(
        app: &AppState,
        node: &NodeState,
        lease: &SessionLease,
    ) -> Result<Self, CommandError> {
        app.session()
            .matching(lease, |_| {
                if app.app_lock().is_locked() {
                    return Err(CommandError::Authorization("app locked".into()));
                }
                #[cfg(test)]
                if let Some(entered) = app.owner_command_captured.lock().unwrap().as_ref() {
                    let _ = entered.send("owner-entry");
                }
                Ok(Self {
                    app: app.clone(),
                    node: node.clone(),
                    lease: lease.clone(),
                    sensitive: None,
                    startup_ticket: None,
                    feature: None,
                })
            })
            .map_err(CommandError::Authorization)?
    }

    pub(crate) fn for_startup(
        app: &AppState,
        node: &NodeState,
        authority: &crate::chat_commands::RuntimeAuthority,
    ) -> Result<Self, CommandError> {
        let mut admission = Self::capture_lease(app, node, &authority.lease)?;
        admission.startup_ticket = Some(authority.ticket);
        Ok(admission)
    }

    pub(crate) fn feature_lease(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        self.feature.clone()
    }

    pub(crate) async fn for_feature(
        mut self,
        feature: mesh_talk_core::node::OptionalFeature,
    ) -> Result<Self, CommandError> {
        let lease = self
            .with_runtime(|runtime| {
                runtime
                    .handle()
                    .feature_lease(feature)
                    .ok_or_else(|| CommandError::Authorization("feature disabled".into()))
            })
            .await?;
        self.feature = Some(lease);
        Ok(self)
    }
    fn check_startup(&self) -> Result<(), CommandError> {
        if self
            .feature
            .as_ref()
            .is_some_and(|lease| lease.has_changed().unwrap_or(true))
        {
            return Err(CommandError::Authorization("feature disabled".into()));
        }
        if self
            .startup_ticket
            .is_some_and(|ticket| !self.node.ticket_current(ticket))
        {
            return Err(CommandError::Authorization("startup superseded".into()));
        }
        Ok(())
    }

    fn capture_for(
        app: &AppState,
        node: &NodeState,
        owner: Option<&str>,
    ) -> Result<Self, CommandError> {
        let lease = app
            .session()
            .capture()
            .map_err(CommandError::Authorization)?;
        if owner.is_some_and(|owner| lease.owner() != owner) {
            return Err(CommandError::Authorization("session owner mismatch".into()));
        }
        if app.app_lock().is_locked() {
            return Err(CommandError::Authorization("app locked".into()));
        }
        #[cfg(test)]
        if let Some(entered) = app.owner_command_captured.lock().unwrap().as_ref() {
            let _ = entered.send("owner-entry");
        }
        Ok(Self {
            app: app.clone(),
            node: node.clone(),
            lease,
            sensitive: None,
            startup_ticket: None,
            feature: None,
        })
    }

    pub(crate) async fn verify_identity(
        mut self,
        password: Option<String>,
        reason: &'static str,
    ) -> Result<Self, CommandError> {
        self.sensitive = Some(
            crate::app_lock::SensitiveAction::verify(&self.app, &self.lease, password, reason)
                .await?,
        );
        Ok(self)
    }

    pub(crate) fn sensitive_commit<T>(
        &self,
        operation: impl FnOnce() -> Result<T, CommandError>,
    ) -> Result<T, CommandError> {
        match &self.sensitive {
            Some(proof) => proof.commit(operation),
            None => operation(),
        }
    }

    pub(crate) fn lease(&self) -> &SessionLease {
        &self.lease
    }

    /// Atomically update private session metadata under the exact runtime installation.
    pub(crate) fn update_session<T>(
        &self,
        runtime: &NodeRuntime,
        operation: impl FnOnce(&mut crate::state::SessionInfo) -> Result<T, CommandError>,
    ) -> Result<T, CommandError> {
        self.app
            .session()
            .matching(&self.lease, |info| {
                self.check_startup()?;
                self.node.check_installation(&self.lease)?;
                if runtime.host_account_id() != Some(self.lease.owner())
                    || self.app.app_lock().is_locked()
                {
                    return Err(CommandError::Authorization(
                        "runtime session unavailable".into(),
                    ));
                }
                self.sensitive_commit(|| operation(info))
            })
            .map_err(CommandError::Authorization)?
    }

    /// Enclose a synchronous operation in current installation and session authority.
    pub(crate) fn checked<T>(
        &self,
        runtime: &NodeRuntime,
        operation: impl FnOnce() -> Result<T, CommandError>,
    ) -> Result<T, CommandError> {
        self.node
            .with_session_runtime(self.app.session(), &self.lease, runtime, || {
                self.check_startup()?;
                if self.app.app_lock().is_locked() {
                    return Err(CommandError::Authorization("app locked".into()));
                }
                match &self.sensitive {
                    Some(proof) => proof.commit(operation),
                    None => operation(),
                }
            })
    }

    /// Run a synchronous observation or mutation while both runtime and session
    /// guards and one app-lock revision guard are held. A verified sensitive
    /// action already owns that last guard; never acquire it a second time.
    pub(crate) fn checked_at_lock_revision<T>(
        &self,
        runtime: &NodeRuntime,
        revision: u64,
        operation: impl FnOnce() -> Result<T, CommandError>,
    ) -> Result<T, CommandError> {
        self.node
            .with_session_runtime(self.app.session(), &self.lease, runtime, || {
                self.check_startup()?;
                match &self.sensitive {
                    Some(proof) => proof.commit_at_revision(revision, operation),
                    None => self
                        .app
                        .app_lock()
                        .with_unchanged_revision(revision, operation),
                }
            })
    }

    /// Run a synchronous observation or mutation while both runtime and session
    /// guards are held. A returned Node handle does not carry this authority
    /// into later asynchronous work; producers must authorize at their commit.
    pub(crate) async fn with_runtime<T>(
        &self,
        operation: impl FnOnce(&NodeRuntime) -> Result<T, CommandError>,
    ) -> Result<T, CommandError> {
        let guard = tokio::time::timeout(std::time::Duration::from_secs(5), self.node.0.read())
            .await
            .map_err(|_| CommandError::Internal("runtime admission timed out".into()))?;
        let runtime = guard.as_ref().ok_or_else(CommandError::not_started)?;
        self.checked(runtime, || operation(runtime))
    }

    /// Build the callback used by Core producers that commit after an async
    /// transfer step. The callback rechecks the exact installed runtime and
    /// lock revision at the commit seam instead of trusting command entry.
    pub(crate) async fn file_authority(
        &self,
        revision: u64,
    ) -> Result<
        (
            Arc<mesh_talk_core::node::Node>,
            mesh_talk_core::node::direct_file::Authority,
        ),
        CommandError,
    > {
        let handle = self.with_runtime(|runtime| Ok(runtime.handle())).await?;
        let expected = Arc::downgrade(&handle);
        let state = self.node.clone();
        let admission = self.clone();
        let authority = Arc::new(move |commit: &mut dyn FnMut() -> io::Result<()>| {
            let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
            let slot = state.0.try_read().map_err(|_| denied())?;
            let runtime = slot.as_ref().ok_or_else(denied)?;
            if !Arc::ptr_eq(&runtime.handle(), &expected.upgrade().ok_or_else(denied)?) {
                return Err(denied());
            }
            admission
                .checked_at_lock_revision(runtime, revision, || Ok(commit()))
                .map_err(|_| denied())?
        });
        Ok((handle, authority))
    }

    pub(crate) fn authorize_accept(
        &self,
        runtime: &NodeRuntime,
        accept: &mut dyn FnMut() -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        // The session guard encloses each synchronous producer (local grant and WAL),
        // not just a preceding check. No session guard crosses an async policy wait.
        let result = self
            .checked(runtime, || Ok(accept()))
            .map_err(|error| NodeError::Authorization(error.to_string()))?;
        #[cfg(test)]
        if result.is_ok()
            && let Some(entered) = self.app.owner_command_captured.lock().unwrap().as_ref()
        {
            let _ = entered.send("owner-authorized");
        }
        result
    }

    /// Enclose a synchronous privacy commit with the same session, installation
    /// and app-lock authority as durable acceptance. Core calls this outside
    /// its state lock after awaiting the policy gate.
    pub(crate) fn authorize_io(
        &self,
        runtime: &NodeRuntime,
        commit: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        self.checked(runtime, || Ok(commit())).map_err(|error| {
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, error.to_string())
        })?
    }

    /// Stage and verify filesystem work on the blocking pool without holding the
    /// session or app lock. The producer must guard every publication and durable
    /// commit with the captured revision.
    pub(crate) async fn blocking_at_commit<T: Send + 'static>(
        self,
        operation: impl FnOnce(&NodeRuntime, &Self, u64) -> Result<T, CommandError> + Send + 'static,
    ) -> Result<T, CommandError> {
        let revision = self.app.app_lock().authorization_revision()?;
        let guard = self.node.0.clone().read_owned().await;
        tokio::task::spawn_blocking(move || {
            let runtime = guard.as_ref().ok_or_else(CommandError::not_started)?;
            self.checked_at_lock_revision(runtime, revision, || Ok(()))?;
            operation(runtime, &self, revision)
        })
        .await
        .map_err(|_| CommandError::Internal("blocking runtime operation terminated".into()))?
    }

    /// Reuse one concrete callback type across generic producers. The revision
    /// is captured here, but authority is checked afresh at every commit.
    pub(crate) fn commit_guard<'a>(
        &'a self,
        runtime: &'a NodeRuntime,
        revision: u64,
    ) -> impl Fn(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + 'a {
        move |commit| self.authorize_at_lock_revision(runtime, revision, commit)
    }

    pub(crate) fn authorize_at_lock_revision(
        &self,
        runtime: &NodeRuntime,
        revision: u64,
        commit: &mut dyn FnMut() -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        self.checked_at_lock_revision(runtime, revision, || Ok(commit()))
            .map_err(|error| NodeError::Authorization(error.to_string()))?
    }

    /// Blocking producers retain runtime lifecycle ownership through completion,
    /// including cancellation of their originating IPC future.
    pub(crate) async fn blocking<T: Send + 'static>(
        self,
        operation: impl FnOnce(&NodeRuntime, &Self) -> Result<T, CommandError> + Send + 'static,
    ) -> Result<T, CommandError> {
        let guard = self.node.0.clone().read_owned().await;
        tokio::task::spawn_blocking(move || {
            let runtime = guard.as_ref().ok_or_else(CommandError::not_started)?;
            self.checked(runtime, || operation(runtime, &self))
        })
        .await
        .map_err(|_| CommandError::Internal("blocking runtime operation terminated".into()))?
    }

    pub(crate) async fn detached<T: Send + 'static>(
        self,
        operation: impl for<'a> FnOnce(&'a NodeRuntime, &'a Self) -> AdmissionFuture<'a, T>
        + Send
        + 'static,
    ) -> Result<T, CommandError> {
        let guard = self.node.0.clone().read_owned().await;
        tokio::spawn(async move {
            let runtime = guard.as_ref().ok_or_else(CommandError::not_started)?;
            #[cfg(test)]
            if let Some(entered) = self.app.owner_command_captured.lock().unwrap().as_ref() {
                // Distinguish a live detached owner from queued mutex admission.
                let _ = entered.send("owner-producer");
            }
            self.checked(runtime, || Ok(()))?;
            operation(runtime, &self).await
        })
        .await
        .map_err(|_| CommandError::Internal("enqueue operation terminated".into()))?
    }
}

#[cfg(test)]
mod integration_lease_tests {
    use super::*;

    fn fixture() -> (
        tempfile::TempDir,
        AppState,
        NodeState,
        crate::services::user::User,
    ) {
        let root = tempfile::tempdir().unwrap();
        let app = AppState::new(crate::services::auth_service::AuthService::new(
            std::sync::Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
            )),
        ));
        let user = crate::services::user::User {
            user_id: "integration-owner".into(),
            account_login_name: None,
            name: "integration".into(),
            display_name: "Integration".into(),
            address: "local".into(),
            created_at: 0,
            last_seen: 0,
            is_online: true,
        };
        (root, app, NodeState::empty(), user)
    }

    #[tokio::test(start_paused = true)]
    async fn linked_adoption_deadline_expires_at_initial_node_lock_without_requesting_startup() {
        let (_root, app, node, user) = fixture();
        app.session().publish("token".into(), user, "pw".into());
        let shell = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let guard = node.0.write().await;
        let started = tokio::time::Instant::now();
        let result =
            crate::linked_account::adopt_linked_account(shell.handle().clone(), &app, &node).await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("before runtime restart")
        );
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(90));
        drop(guard);
        tokio::task::yield_now().await;
        assert!(node.ticket_current(0));
    }

    #[tokio::test]
    async fn linked_adoption_observes_delayed_and_existing_access_only_for_its_installation() {
        use crate::chat_commands::RuntimeAuthority;
        use crate::linked_account::wait_for_account_access;
        let (root, app, node, user) = fixture();
        let lease = app.session().publish("token".into(), user, "pw".into());
        let start = || {
            RuntimeAuthority::request(app.session().clone(), lease.clone(), node.clone()).unwrap()
        };
        let root_path = root.path();
        let install = |authority: RuntimeAuthority| async move {
            let mut permit = authority.begin().await.unwrap();
            if let Some(retired) = permit.take_retired() {
                retired.close().unwrap();
            }
            let runtime = NodeRuntime::start(
                root_path,
                "integration-owner",
                "Owner",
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
            assert!(permit.install(runtime).await);
        };
        let startup = start();
        install(startup.clone()).await;
        let admission = RuntimeAdmission::for_startup(&app, &node, &startup).unwrap();
        let account = admission
            .with_runtime(|rt| Ok(rt.account_id().to_owned()))
            .await
            .unwrap();
        assert!(
            wait_for_account_access(&node, &admission, "wrong-account")
                .await
                .is_err()
        );
        let delayed = wait_for_account_access(&node, &admission, &account);
        tokio::pin!(delayed);
        tokio::select! {
            biased;
            _ = &mut delayed => panic!("access should wait for a committed record"),
            _ = std::future::ready(()) => {}
        }
        admission
            .with_runtime(|rt| {
                rt.handle()
                    .publish_account_access_if(vec![1], |commit| commit())?;
                Ok(())
            })
            .await
            .unwrap();
        delayed.await.unwrap();
        wait_for_account_access(&node, &admission, &account)
            .await
            .unwrap();
        install(start()).await;
        // The replacement has the same owner, session, account and stored record.
        assert!(
            wait_for_account_access(&node, &admission, &account)
                .await
                .is_err()
        );
        node.0.write().await.take().unwrap().stop().await;
    }

    async fn drive_fixture() -> (tempfile::TempDir, AppState, NodeState) {
        let (root, app, node, user) = fixture();
        app.session().publish("token".into(), user, "pw".into());
        let runtime = NodeRuntime::start(
            root.path(),
            "integration-owner",
            "Owner",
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
        *node.0.write().await = Some(runtime);
        (root, app, node)
    }

    #[tokio::test]
    async fn drive_commands_preserve_local_bytes_across_rejected_transfers() {
        use crate::drive::{RemoteAction, owner_drive, owner_drive_remote, owner_drive_send_copy};
        use mesh_talk_core::node::{DriveAction, OptionalFeature::Drive, ReplicaAction};
        use tauri::Manager;

        let (root, app, node) = drive_fixture().await;
        let shell = tauri::test::mock_builder()
            .manage(app)
            .manage(node.clone())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let owner = "integration-owner";
        let local = |action| owner_drive(owner.into(), action, shell.state(), shell.state());
        let list = || DriveAction::List {
            parent: String::new(),
            query: String::new(),
            offset: 0,
            trash: false,
        };
        let input = root.path().join("original.txt");
        let output = root.path().join("export.txt");
        let bytes = b"one private drive entry";
        std::fs::write(&input, bytes).unwrap();
        let import = || DriveAction::Import {
            parent: String::new(),
            path: input.clone(),
        };
        let handle = node.0.read().await.as_ref().unwrap().handle();
        handle.set_optional_feature(Drive, false);
        assert!(matches!(
            local(import()).await,
            Err(CommandError::Authorization(_))
        ));
        handle.set_optional_feature(Drive, true);
        assert!(local(list()).await.unwrap().entries.is_empty());
        local(import()).await.unwrap();
        let page = local(list()).await.unwrap();
        assert_eq!(page.entries.len(), 1);
        let entry = &page.entries[0];
        assert_eq!(entry.name, "original.txt");
        let copy = |target, group| {
            owner_drive_send_copy(
                owner.into(),
                entry.id.clone(),
                entry.revision,
                target,
                group,
                shell.state(),
                shell.state(),
            )
        };
        assert!(matches!(
            copy("ab".repeat(32), false).await,
            Err(CommandError::PeerUnknown(_))
        ));
        assert!(matches!(
            copy("cd".repeat(32), true).await,
            Err(CommandError::Internal(reason)) if reason.contains("unknown channel")
        ));

        // A bad remote reference cannot replace the original or leave a
        // download behind. Each refusal must also release the Drive job slot.
        for action in [
            RemoteAction::OpenLink {
                link: "invalid".into(),
                path: output.clone(),
            },
            RemoteAction::Place {
                id: "invalid".into(),
                revision: 1,
            },
            RemoteAction::Resume {
                id: "invalid".into(),
                revision: 1,
            },
            RemoteAction::Replica {
                id: "invalid".into(),
                revision: 1,
                operation: ReplicaAction::Retain,
            },
            RemoteAction::Save {
                id: entry.id.clone(),
                revision: entry.revision,
                name: entry.name.clone(),
                sha256: None,
                alternatives: vec![],
                group: None,
                sync: None,
            },
            RemoteAction::Download {
                id: entry.id.clone(),
                revision: entry.revision,
                sha256: None,
                alternatives: vec![],
                path: output.clone(),
            },
        ] {
            let result = owner_drive_remote(
                owner.into(),
                "unavailable".into(),
                "unavailable".into(),
                action,
                shell.state(),
                shell.state(),
            )
            .await;
            assert!(
                matches!(result, Err(CommandError::InvalidInput(message)) if message != "Drive is busy")
            );
            assert!(!output.exists());
        }
        assert_eq!(local(list()).await.unwrap().entries.len(), 1);
        local(DriveAction::Export {
            id: entry.id.clone(),
            revision: entry.revision,
            path: output.clone(),
        })
        .await
        .unwrap();
        assert_eq!(std::fs::read(output).unwrap(), bytes);
        drop(handle);
        let runtime = node.0.write().await.take().unwrap();
        runtime.stop().await;
    }

    #[tokio::test]
    async fn optional_features_retire_drive_commits_across_reactivation() {
        use mesh_talk_core::node::OptionalFeature::Drive;
        let (_root, app, node) = drive_fixture().await;
        let handle = node.0.read().await.as_ref().unwrap().handle();
        let admission = RuntimeAdmission::capture_current(&app, &node).unwrap();
        let stale = admission.clone().for_feature(Drive).await.unwrap();
        {
            let installed = node.0.read().await;
            let runtime = installed.as_ref().unwrap();
            let revision = app.app_lock().authorization_revision().unwrap();
            let guard = stale.commit_guard(runtime, revision);
            let mut writes = 0;
            let mut publish = || {
                writes += 1;
                Ok(())
            };
            guard(&mut publish).unwrap();
            handle.set_optional_feature(Drive, false);
            assert!(guard(&mut publish).is_err());
            handle.set_optional_feature(Drive, true);
            assert!(guard(&mut publish).is_err());
            assert_eq!(writes, 1);
        }
        handle.set_optional_feature(Drive, false);
        assert!(admission.clone().for_feature(Drive).await.is_err());
        handle.set_optional_feature(Drive, true);
        let committed = std::sync::atomic::AtomicBool::new(false);
        let commit = |_: &NodeRuntime| {
            committed.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        };
        assert!(stale.with_runtime(commit).await.is_err());
        assert!(!committed.load(std::sync::atomic::Ordering::Relaxed));
        admission
            .for_feature(Drive)
            .await
            .unwrap()
            .with_runtime(commit)
            .await
            .unwrap();
        assert!(committed.load(std::sync::atomic::Ordering::Relaxed));
        drop(handle);
        node.0.write().await.take().unwrap().stop().await;
    }

    #[tokio::test]
    async fn stalled_producer_allows_observation_but_prevents_runtime_retirement() {
        let (root, app, node, user) = fixture();
        app.session().publish("token".into(), user, "pw".into());
        let runtime = NodeRuntime::start(
            root.path(),
            "integration-owner",
            "Owner",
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
        let channel = runtime
            .handle()
            .create_channel("Concurrent send", vec![])
            .await
            .unwrap();
        *node.0.write().await = Some(runtime);
        let producer = RuntimeAdmission::capture_current(&app, &node).unwrap();
        let observer = RuntimeAdmission::capture_current(&app, &node).unwrap();
        let sender = RuntimeAdmission::capture_current(&app, &node).unwrap();
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, blocked) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(producer.detached(move |_, _| {
            Box::pin(async move {
                entered.send(()).unwrap();
                blocked.await.unwrap();
                Ok(())
            })
        }));
        started.await.unwrap();
        let observed = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            observer.with_runtime(|runtime| Ok(runtime.user_id().to_owned())),
        )
        .await;
        let sent = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            sender.detached(move |runtime, admission| {
                Box::pin(async move {
                    runtime
                        .handle()
                        .send_channel_message_reply_expiring_if(
                            channel,
                            b"hi",
                            None,
                            None,
                            |commit| admission.authorize_accept(runtime, commit),
                        )
                        .await
                        .map_err(CommandError::from)
                })
            }),
        )
        .await;
        let retirement_blocked = node.0.try_write().is_err();
        release.send(()).unwrap();
        task.await.unwrap().unwrap();
        node.0.write().await.take().unwrap().stop().await;
        assert!(
            observed.is_ok_and(|result| result.is_ok()),
            "a stalled send must not block identity/history/presence observations"
        );
        assert!(
            retirement_blocked,
            "retirement must still wait for the active producer"
        );
        assert!(
            sent.as_ref().is_ok_and(|result| result.is_ok()),
            "a stalled producer must not queue an unrelated channel send: {sent:?}"
        );
    }

    #[test]
    fn integrations_lease_rejects_replacement_login_even_for_same_owner() {
        let (_root, app, node, user) = fixture();
        let original = app
            .session()
            .publish("old".into(), user.clone(), "pw".into());
        assert!(RuntimeAdmission::capture_lease(&app, &node, &original).is_ok());
        app.session().publish("new".into(), user, "pw".into());
        assert!(RuntimeAdmission::capture_lease(&app, &node, &original).is_err());
    }

    #[test]
    fn prepared_security_publication_rejects_logout_without_blocking_it() {
        let (_root, app, node, user) = fixture();
        let manager = app.auth_service().identity_manager().clone();
        manager.register_user("integration", "pw").unwrap();
        app.session().publish("token".into(), user, "pw".into());
        let admission = RuntimeAdmission::capture_current(&app, &node).unwrap();
        let (ready, entered) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let incoming = mesh_talk_core::identity::account_security::AccountSecurity {
                version: 1,
                generation: 1,
                ..Default::default()
            };
            manager.import_account_security_if("integration", "pw", 0, incoming, |commit| {
                ready.send(()).unwrap();
                resume.recv().unwrap();
                admission
                    .app
                    .session()
                    .matching(admission.lease(), |_| commit())
                    .map_err(|e| {
                        mesh_talk_core::identity::errors::IdentityError::StorageError(e.to_string())
                    })?
            })
        });
        entered
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap();
        app.session().clear();
        release.send(()).unwrap();
        assert!(worker.join().unwrap().is_err());
        assert_eq!(
            app.auth_service()
                .identity_manager()
                .export_account_security("integration", "pw")
                .unwrap()
                .generation,
            0
        );
    }

    #[test]
    fn integrations_lease_rejects_logout() {
        let (_root, app, node, user) = fixture();
        let lease = app.session().publish("old".into(), user, "pw".into());
        app.session().clear();
        assert!(RuntimeAdmission::capture_lease(&app, &node, &lease).is_err());
    }
}
