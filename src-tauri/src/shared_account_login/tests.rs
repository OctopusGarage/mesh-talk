use super::*;
use crate::services::auth_service::AuthService;
use mesh_talk_core::{identity::manager::IdentityManager, storage::file_manager::FileManager};
use std::{sync::Arc, time::Duration};

struct Fixture {
    root: tempfile::TempDir,
    app: AppState,
    node: NodeState,
    admission: RuntimeAdmission,
    authority: RuntimeAuthority,
}

impl Fixture {
    async fn new(name: &str, raw_password: &str) -> Self {
        Self::create(name, raw_password).await
    }

    async fn local(name: &str, raw_password: &str) -> Self {
        Self::create(name, raw_password).await
    }

    async fn create(name: &str, raw_password: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let auth = AuthService::new(Arc::new(IdentityManager::new(FileManager::new(
            root.path().to_owned(),
        ))));
        auth.register(name.into(), raw_password.into(), "fixture".into())
            .unwrap();
        auth.login(name.into(), raw_password.into()).unwrap();
        let app = AppState::new(auth);
        let node = NodeState::empty();
        let lease = app.session().capture().unwrap();
        let authority =
            RuntimeAuthority::request(app.session().clone(), lease.clone(), node.clone()).unwrap();
        let permit = authority.begin().await.unwrap();
        let runtime = start(root.path(), lease.owner(), name, raw_password).await;
        assert!(permit.install(runtime).await);
        let admission = RuntimeAdmission::capture_lease(&app, &node, &lease).unwrap();
        Self {
            root,
            app,
            node,
            admission,
            authority,
        }
    }

    async fn stop(&self) {
        let runtime = self.node.0.write().await.take().unwrap();
        runtime.stop().await;
    }
}

#[tokio::test]
async fn settled_shared_login_waits_for_sparse_repair_in_actual_worker() {
    let fixture = Fixture::new("settled-login-owner", "private-password").await;
    let snapshot = initialize(&fixture).await;
    {
        let guard = fixture.node.0.read().await;
        let runtime = guard.as_ref().unwrap();
        // Install the exact real source before observing its settled owner.
        install(
            fixture.root.path(),
            &fixture.app,
            &fixture.admission,
            runtime,
            &snapshot,
        )
        .unwrap();
    }
    let app = tauri::test::mock_builder()
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let (shutdown, stopping) = tokio::sync::oneshot::channel();
    let (completed, mut completions) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(reconcile_inner(
        app.handle().clone(),
        fixture.root.path().to_owned(),
        fixture.authority.clone(),
        fixture.app.clone(),
        fixture.node.clone(),
        stopping,
        Some(completed),
    ));
    let initial = tokio::time::timeout(Duration::from_secs(3), completions.recv()).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(299)).await;
    // Let the actual blocking owner finish using real time. Paused Tokio must
    // not auto-advance through the repair deadline while awaiting filesystem I/O.
    tokio::time::resume();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut premature = 0;
    while completions.try_recv().is_ok() {
        premature += 1;
    }
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::time::resume();
    let repair = tokio::time::timeout(Duration::from_secs(3), completions.recv()).await;
    let _ = shutdown.send(());
    task.await.unwrap();
    fixture.stop().await;
    assert!(
        matches!(initial, Ok(Some(()))),
        "startup must evaluate current login"
    );
    assert_eq!(
        premature, 0,
        "settled login must not decode/read its applied stamp before sparse repair"
    );
    assert!(
        matches!(repair, Ok(Some(()))),
        "the integrity deadline must still evaluate the real worker"
    );
}

#[tokio::test]
async fn shared_login_source_changes_while_auth_waits_retain_one_noop_followup() {
    let fixture = Fixture::new("login-event-owner", "private-password").await;
    let snapshot = initialize(&fixture).await;
    let handle = fixture.node.0.read().await.as_ref().unwrap().handle();
    let held = fixture.app.auth_operation.clone().lock_owned().await;
    let (captured, entered) = std::sync::mpsc::channel();
    *fixture.app.owner_command_captured.lock().unwrap() = Some(captured);
    let app = tauri::test::mock_builder()
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let (shutdown, stopping) = tokio::sync::oneshot::channel();
    let (completed, mut completions) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(reconcile_inner(
        app.handle().clone(),
        fixture.root.path().to_owned(),
        fixture.authority.clone(),
        fixture.app.clone(),
        fixture.node.clone(),
        stopping,
        Some(completed),
    ));
    // Existing admission instrumentation proves subscription/ack happened and
    // the initial real application is now waiting for its auth owner.
    let started = tokio::task::spawn_blocking(move || entered.recv_timeout(Duration::from_secs(3)))
        .await
        .unwrap();
    let mut newest = snapshot;
    for _ in 0..3 {
        newest = handle
            .publish_account_access_if(newest.payload().to_vec(), |commit| commit())
            .unwrap();
    }
    drop(held);
    let first = tokio::time::timeout(Duration::from_secs(3), completions.recv()).await;
    let followup = tokio::time::timeout(Duration::from_secs(1), completions.recv()).await;
    let applied: Applied = crate::config_store::read_account(
        &path(
            fixture.root.path(),
            fixture.admission.lease().owner(),
            "account-login-applied.json",
        )
        .unwrap(),
    )
    .unwrap();
    let extra = completions.try_recv();
    let _ = shutdown.send(());
    task.await.unwrap();
    *fixture.app.owner_command_captured.lock().unwrap() = None;
    fixture.stop().await;
    assert!(
        started.is_ok(),
        "initial current admission must run before source replacement"
    );
    assert!(matches!(first, Ok(Some(()))));
    assert!(
        matches!(followup, Ok(Some(()))),
        "source changes while auth waits must retain one immediate current/noop follow-up"
    );
    assert!(
        extra.is_err(),
        "coalesced source events must not manufacture extra applications"
    );
    assert_eq!(applied.revision, newest.revision());
}

#[tokio::test]
async fn shared_login_locked_source_retries_after_unlock_without_another_event() {
    let fixture = Fixture::new("locked-login-owner", "private-password").await;
    let previous = initialize(&fixture).await;
    let app = tauri::test::mock_builder()
        .manage(fixture.app.clone())
        .manage(fixture.app.app_lock().clone())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    crate::app_lock::lock_app(
        app.state::<AppState>(),
        app.state::<crate::app_lock::AppLock>(),
    )
    .unwrap();
    let handle = fixture.node.0.read().await.as_ref().unwrap().handle();
    let newest = handle
        .publish_account_access_if(previous.payload().to_vec(), |commit| commit())
        .unwrap();
    let (shutdown, stopping) = tokio::sync::oneshot::channel();
    let (completed, mut completions) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(reconcile_inner(
        app.handle().clone(),
        fixture.root.path().to_owned(),
        fixture.authority.clone(),
        fixture.app.clone(),
        fixture.node.clone(),
        stopping,
        Some(completed),
    ));
    let denied = tokio::time::timeout(Duration::from_secs(3), completions.recv()).await;
    let stamp_path = path(
        fixture.root.path(),
        fixture.admission.lease().owner(),
        "account-login-applied.json",
    )
    .unwrap();
    let locked: Applied = crate::config_store::read_account(&stamp_path).unwrap();
    // Same production revision-changing unlock state used by existing stale
    // credential tests; no new source event accompanies this recovery.
    fixture.app.app_lock().clear();
    let recovered = tokio::time::timeout(Duration::from_secs(3), completions.recv()).await;
    let applied: Applied = crate::config_store::read_account(&stamp_path).unwrap();
    let _ = shutdown.send(());
    task.await.unwrap();
    fixture.stop().await;
    assert!(matches!(denied, Ok(Some(()))));
    assert_eq!(
        locked.revision,
        previous.revision(),
        "locked admission must not apply credentials"
    );
    assert!(
        matches!(recovered, Ok(Some(()))),
        "acknowledged locked work must retain its short recovery deadline"
    );
    assert_eq!(applied.revision, newest.revision());
}

#[tokio::test]
async fn native_login_persistence_does_not_hold_runtime_retirement_or_publish_after_stop() {
    use tauri::Listener;

    let name = "linked-credential-retirement";
    let fixture = Fixture::local(name, "private-password").await;
    let settings =
        crate::settings::SettingsState::isolated(fixture.root.path().join("settings.json"));
    let app = tauri::test::mock_builder()
        .manage(settings.clone())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let published = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = published.clone();
    app.listen("account-profile-changed", move |_| {
        observed.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    crate::session_store::before_next_io(
        name,
        "save",
        Box::new(move || {
            let _ = entered.send(());
            let _ = held.recv();
        }),
    );
    {
        let mut guard = fixture.node.0.write().await;
        let runtime = guard.as_mut().unwrap();
        initialize_source(&fixture.app, &fixture.admission, runtime).unwrap();
        let (shutdown, stopping) = tokio::sync::oneshot::channel();
        runtime.register_graceful_host_task(
            shutdown,
            tokio::spawn(reconcile(
                app.handle().clone(),
                fixture.root.path().to_owned(),
                fixture.authority.clone(),
                fixture.app.clone(),
                fixture.node.clone(),
                stopping,
            )),
        );
    }
    tokio::time::timeout(Duration::from_secs(10), waiting)
        .await
        .unwrap()
        .unwrap();
    let node = fixture.node.clone();
    let ticket = node.next_lifecycle_ticket();
    let mut retirement = tokio::spawn(async move {
        node.retire_if_current(ticket, async {}).await;
    });
    let retired_before_release =
        tokio::time::timeout(Duration::from_secs(1), &mut retirement).await;
    let auth_still_owned = fixture.app.auth_operation.try_lock().is_err();
    // Release the fake provider and drain the actual auth owner before asserting,
    // including RED: an uncancellable test worker must never outlive its fixture.
    release.send(()).unwrap();
    if retired_before_release.is_err() {
        retirement.await.unwrap();
    } else {
        retired_before_release.as_ref().unwrap().as_ref().unwrap();
    }
    let _drained = fixture.app.auth_operation.lock().await;
    assert!(
        retired_before_release.is_ok(),
        "native credential persistence retained runtime retirement"
    );
    assert!(
        auth_still_owned,
        "runtime retirement released credential write ordering"
    );
    assert!(fixture.node.0.read().await.is_none());
    assert!(settings.get().last_user.is_none());
    assert!(
        crate::session_store::load(name).is_none(),
        "retired runtime left a saved credential"
    );
    assert!(!published.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn verified_login_persistence_uses_one_app_lock_authorization() {
    let fixture = Fixture::local("verified-linked-login", "private-password").await;
    fixture.app.app_lock().set_identity_verifier(|| Ok(()));
    let admission = fixture
        .admission
        .clone()
        .verify_identity(None, "link a Mesh-Talk device")
        .await
        .unwrap();
    {
        let guard = fixture.node.0.read().await;
        let revision = fixture.app.app_lock().authorization_revision().unwrap();
        assert!(
            admission
                .checked_at_lock_revision(
                    guard.as_ref().unwrap(),
                    revision.wrapping_add(1),
                    || -> Result<(), CommandError> {
                        panic!("a sensitive proof cannot authorize a different revision")
                    },
                )
                .is_err()
        );
        initialize_source(&fixture.app, &admission, guard.as_ref().unwrap()).unwrap();
    }
    let settings =
        crate::settings::SettingsState::isolated(fixture.root.path().join("settings.json"));
    let app = tauri::test::mock_builder()
        .manage(settings.clone())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(2),
        apply_current(
            app.handle().clone(),
            fixture.root.path().to_owned(),
            fixture.app.clone(),
            fixture.node.clone(),
            admission,
        ),
    )
    .await
    .expect("verified login must not reacquire its held app-lock mutex")
    .unwrap();
    assert_eq!(
        settings.get().last_user.as_deref(),
        Some("verified-linked-login")
    );
    crate::session_store::clear("verified-linked-login");
    fixture.stop().await;
}

#[tokio::test]
async fn native_login_persistence_keeps_auth_order_after_cancellation_and_rechecks_lock_revision() {
    use tauri::Listener;

    for (verified, cancel, invalidate) in [false, true].into_iter().flat_map(|verified| {
        [(false, false), (true, false), (false, true), (true, true)]
            .map(|(cancel, invalidate)| (verified, cancel, invalidate))
    }) {
        let name = format!("linked-credential-{verified}-{cancel}-{invalidate}");
        let fixture = Fixture::local(&name, "private-password").await;
        let admission = if verified {
            fixture.app.app_lock().set_identity_verifier(|| Ok(()));
            fixture
                .admission
                .clone()
                .verify_identity(None, "link a Mesh-Talk device")
                .await
                .unwrap()
        } else {
            fixture.admission.clone()
        };
        let settings =
            crate::settings::SettingsState::isolated(fixture.root.path().join("settings.json"));
        let app = tauri::test::mock_builder()
            .manage(settings.clone())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let published = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = published.clone();
        app.listen("account-profile-changed", move |_| {
            observed.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        {
            let guard = fixture.node.0.read().await;
            initialize_source(&fixture.app, &fixture.admission, guard.as_ref().unwrap()).unwrap();
        }
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        crate::session_store::before_next_io(
            &name,
            "save",
            Box::new(move || {
                let _ = entered.send(());
                let _ = held.recv();
            }),
        );
        let caller = tokio::spawn(apply_current(
            app.handle().clone(),
            fixture.root.path().to_owned(),
            fixture.app.clone(),
            fixture.node.clone(),
            admission,
        ));
        tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .unwrap()
            .unwrap();
        if cancel {
            caller.abort();
        }
        // An IPC cancellation cannot release the actual credential owner. The
        // separate runtime writer and session/app-lock observations stay usable.
        let runtime_available =
            tokio::time::timeout(Duration::from_secs(1), fixture.node.0.write())
                .await
                .is_ok();
        let auth_owned = fixture.app.auth_operation.try_lock().is_err();
        assert!(fixture.app.session().get().is_some());
        if invalidate {
            fixture.app.app_lock().clear();
        }
        release.send(()).unwrap();
        if cancel {
            assert!(caller.await.unwrap_err().is_cancelled());
        } else {
            assert_eq!(caller.await.unwrap().is_err(), invalidate);
        }
        let drained = fixture.app.auth_operation.lock().await;
        assert!(
            runtime_available,
            "native provider retained runtime read guard"
        );
        assert!(
            auth_owned,
            "caller cancellation released native write ordering"
        );
        assert_eq!(settings.get().last_user.is_some(), !invalidate);
        assert_eq!(crate::session_store::load(&name).is_some(), !invalidate);
        assert_eq!(
            published.load(std::sync::atomic::Ordering::SeqCst),
            !invalidate
        );
        crate::session_store::clear(&name);
        drop(drained);
        fixture.stop().await;
    }
}

async fn start(root: &Path, owner: &str, name: &str, password: &str) -> NodeRuntime {
    use mesh_talk_core::node::{RuntimeConfig, RuntimeStartup};

    // The fixture sends one unicast challenge. Keep its exact loopback endpoint
    // through launch instead of sharing a wildcard LAN discovery socket.
    let socket = tokio::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let startup = RuntimeStartup::bounded(RuntimeConfig {
        base_dir: root,
        account_id: owner,
        display_name: name,
        password,
        discovery_port: socket.local_addr().unwrap().port(),
        post_office_enabled: true,
        candidate_source: None,
    })
    .with_discovery_socket(socket);
    NodeRuntime::start_owned(startup, |_| Ok(()), |launch| launch(name))
        .await
        .unwrap()
}

async fn initialize(fixture: &Fixture) -> AccountAccessSnapshot {
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    initialize_source(&fixture.app, &fixture.admission, runtime).unwrap();
    let snapshot = runtime.handle().account_access_snapshot().unwrap();
    install(
        fixture.root.path(),
        &fixture.app,
        &fixture.admission,
        runtime,
        &snapshot,
    )
    .unwrap();
    snapshot
}

async fn discover(source: &NodeRuntime, target: &NodeRuntime) -> std::io::Result<()> {
    target
        .probe_endpoint(([127, 0, 0, 1], source.discovery_port()).into())
        .await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if target
                .handle()
                .cached_peer_snapshot_async()
                .await?
                .iter()
                .any(|peer| {
                    peer.public.user_id() == source.user_id()
                        && peer.account_id.as_deref() == Some(source.account_id())
                })
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "signed loopback discovery must expose source account",
        )
    })?
}

#[tokio::test]
async fn discovery_fixture_reports_peer_cache_failure_before_its_deadline() {
    let source = Fixture::new("discovery-source", "source-password").await;
    let target = Fixture::new("discovery-target", "target-password").await;
    let source_guard = source.node.0.read().await;
    let target_guard = target.node.0.read().await;
    // Linux permits another reusable wildcard socket to bind the same port
    // as a multicast listener, splitting unicast traffic across both sockets.
    #[cfg(target_os = "linux")]
    for runtime in [&source_guard, &target_guard] {
        let port = runtime.as_ref().unwrap().discovery_port();
        assert_eq!(
            mesh_talk_core::transport::net::discovery_socket(port)
                .expect_err("the fixture must own its loopback discovery port")
                .kind(),
            std::io::ErrorKind::AddrInUse,
        );
    }
    let cache = target
        .root
        .path()
        .join("accounts")
        .join(target.admission.lease().owner())
        .join("peer-proofs");
    let original = std::fs::read(&cache).unwrap();
    std::fs::remove_file(&cache).unwrap();
    std::fs::create_dir(&cache).unwrap();
    let result = discover(
        source_guard.as_ref().unwrap(),
        target_guard.as_ref().unwrap(),
    )
    .await;
    std::fs::remove_dir(&cache).unwrap();
    std::fs::write(&cache, original).unwrap();
    let recovered = discover(
        source_guard.as_ref().unwrap(),
        target_guard.as_ref().unwrap(),
    )
    .await;
    drop(target_guard);
    drop(source_guard);
    target.stop().await;
    source.stop().await;
    recovered.expect("discovery must recover after the cache path is restored");
    let error = result.expect_err("a failed peer-cache write cannot certify discovery");
    assert_eq!(
        error.kind(),
        std::io::ErrorKind::Other,
        "the fixture must preserve the peer-cache error: {error:?}"
    );
    assert_eq!(
        error
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<std::io::Error>())
            .map(std::io::Error::kind),
        Some(std::io::ErrorKind::InvalidData),
        "the fixture must expose the invalid cache path, not hide it until its deadline"
    );
}

#[tokio::test]
async fn source_install_preserves_session_authority_and_never_exposes_secrets() {
    let fixture = Fixture::new("Federer", " source-password ").await;
    let before = fixture.app.session().get().unwrap();
    let snapshot = initialize(&fixture).await;
    let after = fixture.app.session().get().unwrap();
    assert_eq!(before.token, after.token);
    assert_eq!(before.user.user_id, after.user.user_id);
    assert!(
        fixture
            .app
            .session()
            .matching(fixture.admission.lease(), |_| ())
            .is_ok()
    );
    assert_eq!(after.user.login_name(), "Federer");
    assert_eq!(after.password, "source-password");
    assert_eq!(after.node_storage_password, " source-password ");
    let public =
        serde_json::to_string(&crate::commands::UserInfo::from(after.user.clone())).unwrap();
    for output in [public, format!("{after:?}"), format!("{snapshot:?}")] {
        assert!(!output.contains("source-password"));
    }
    assert!(
        fixture
            .app
            .auth_service()
            .verify_credentials("Federer", " source-password ")
            .is_ok()
    );
    assert!(
        fixture
            .app
            .auth_service()
            .verify_credentials("Federer", "source-password")
            .is_err()
    );
    let guard = fixture.node.0.read().await;
    assert!(
        install(
            fixture.root.path(),
            &fixture.app,
            &fixture.admission,
            guard.as_ref().unwrap(),
            &snapshot
        )
        .unwrap()
        .is_none()
    );
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn v4_pairing_adopts_login_preserving_storage_device_and_encrypted_history() {
    let source = Fixture::new("Federer", " source-password ").await;
    let target = Fixture::new("Messi10", " target-password ").await;
    {
        let guard = source.node.0.read().await;
        let runtime = guard.as_ref().unwrap();
        for category in all_categories() {
            runtime
                .handle()
                .set_device_sync_category(category, true)
                .unwrap();
        }
    }
    // Exercise mandatory policy propagation through real loopback pairing and
    // the desktop installer, including exclusion of device-local history.
    let manager = source.app.auth_service().identity_manager();
    let mut security = manager
        .export_account_security("Federer", "source-password")
        .unwrap();
    security.generation = 1;
    security.totp = Some(mesh_talk_core::identity::account_security::TotpEnrollment {
        secret: [7; 20],
        recovery_hashes: vec![[8; 32]],
    });
    security.consumed_recovery.push([8; 32]);
    security.last_step = Some(123);
    security.failures = 3;
    security.blocked_until = 9999999999;
    manager
        .import_account_security("Federer", "source-password", 0, security)
        .unwrap();
    initialize(&source).await;
    let previous_snapshot = initialize(&target).await;
    let before = target.app.session().get().unwrap();
    let source_guard = source.node.0.read().await;
    let source_runtime = source_guard.as_ref().unwrap();
    let target_guard = target.node.0.read().await;
    let target_runtime = target_guard.as_ref().unwrap();
    let device = target_runtime.user_id().to_owned();
    let old_account = target_runtime.account_id().to_owned();
    target_runtime
        .send_to_account(&old_account, b"retained local history", None)
        .await
        .unwrap();
    assert_eq!(
        target_runtime
            .account_history(&old_account, 10)
            .unwrap()
            .len(),
        1
    );
    let history_path = target
        .root
        .path()
        .join("accounts")
        .join(&before.user.user_id)
        .join("sent.log");
    let encrypted_history = std::fs::read(&history_path).unwrap();
    assert!(
        !encrypted_history
            .windows(b"retained local history".len())
            .any(|bytes| bytes == b"retained local history")
    );
    // The current desktop's full-sync confirmation explicitly selects these
    // categories before preflight; legacy already-linked devices are covered by
    // direct record application tests without this new adoption policy field.
    for category in all_categories() {
        target_runtime
            .handle()
            .set_device_sync_category(category, true)
            .unwrap();
    }
    discover(source_runtime, target_runtime).await.unwrap();
    let code = source_runtime.start_linking();
    let account = target_runtime
        .link_device_with_account_access_checked_if(
            source_runtime.user_id(),
            &code,
            |snapshot| {
                preflight(
                    target.root.path(),
                    &target.app,
                    &target.admission,
                    target_runtime,
                    snapshot,
                )
            },
            |commit| target.admission.authorize_accept(target_runtime, commit),
        )
        .await
        .unwrap();
    assert_eq!(account, source_runtime.account_id());
    let adoption_path = path(
        target.root.path(),
        target.admission.lease().owner(),
        "account-login-adoption.json",
    )
    .unwrap();
    assert!(adoption_path.exists());
    // A final old-runtime reconciliation may run before the restart. Force a new
    // old-account revision so this exercises a real write, not the stamp no-op.
    let old_snapshot = target_runtime
        .handle()
        .publish_account_access_if(previous_snapshot.payload().to_vec(), |commit| commit())
        .unwrap();
    assert!(
        install(
            target.root.path(),
            &target.app,
            &target.admission,
            target_runtime,
            &old_snapshot
        )
        .unwrap()
        .is_some()
    );
    assert!(
        adoption_path.exists(),
        "old-account reconciliation must retain the pending adoption authority"
    );
    drop(target_guard);
    let runtime = target.node.0.write().await.take().unwrap();
    runtime.stop().await;
    let authority = RuntimeAuthority::request(
        target.app.session().clone(),
        target.admission.lease().clone(),
        target.node.clone(),
    )
    .unwrap();
    let permit = authority.begin().await.unwrap();
    let restarted = start(
        target.root.path(),
        &before.user.user_id,
        "Messi10",
        " target-password ",
    )
    .await;
    assert_eq!(restarted.user_id(), device);
    assert_eq!(restarted.account_id(), account);
    assert_eq!(
        std::fs::read(&history_path).unwrap(),
        encrypted_history,
        "account adoption must retain the encrypted history bytes"
    );
    assert!(permit.install(restarted).await);
    let admission =
        RuntimeAdmission::capture_lease(&target.app, &target.node, target.admission.lease())
            .unwrap();
    let guard = target.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    let snapshot = runtime
        .handle()
        .account_access_snapshot()
        .expect("V3 access survives restart");
    install(
        target.root.path(),
        &target.app,
        &admission,
        runtime,
        &snapshot,
    )
    .unwrap();
    assert!(
        !adoption_path.exists(),
        "successful new-account application consumes the adoption authority"
    );
    let policy = runtime.handle().device_sync_policy();
    assert!(
        policy.history
            && policy.attachments
            && policy.profile
            && policy.appearance
            && policy.contacts
    );
    let after = target.app.session().get().unwrap();
    assert_eq!(after.user.user_id, before.user.user_id);
    assert_eq!(after.user.name, "Messi10");
    assert_eq!(after.token, before.token);
    assert_eq!(after.password, "target-password");
    assert_eq!(after.node_storage_password, " target-password ");
    assert_eq!(after.account_login_password, " source-password ");
    let auth = target.app.auth_service();
    assert_eq!(
        auth.verify_credentials("Federer", " source-password ")
            .unwrap(),
        before.user.user_id
    );
    assert!(
        auth.verify_credentials("Messi10", " target-password ")
            .is_err()
    );
    assert!(
        target
            .root
            .path()
            .join("users/Messi10/meta/user.json")
            .exists()
    );
    assert!(!target.root.path().join("users/Federer").exists());
    drop(guard);
    drop(source_guard);
    target.stop().await;
    let info = target.app.session().get().unwrap();
    let received = target
        .app
        .auth_service()
        .identity_manager()
        .export_account_security(&info.user.name, &info.password)
        .unwrap();
    assert_eq!(received.generation, 1);
    assert_eq!(received.totp.unwrap().secret, [7; 20]);
    assert!(matches!(
        target
            .app
            .auth_service()
            .identity_manager()
            .begin_account_totp_if_disabled(&info.user.name, &info.password, 3000),
        Err(mesh_talk_core::identity::errors::IdentityError::TotpAlreadyEnabled)
    ));
    let uri = crate::account_security::authenticator_uri(&info.user, "TEST");
    assert!(uri.starts_with("otpauth://totp/Mesh-Talk:%46%65%64%65%72%65%72?")); // Federer
    assert!(received.consumed_recovery.is_empty());
    assert_eq!(received.last_step, None);
    assert_eq!(received.failures, 0);
    assert_eq!(received.blocked_until, 0);
    source.stop().await;
}

#[tokio::test]
async fn collision_preflight_rejects_v4_before_account_keystore_adoption() {
    let source = Fixture::new("Federer", "source-password").await;
    let target = Fixture::new("Messi10", "target-password").await;
    initialize(&source).await;
    target
        .app
        .auth_service()
        .register(
            "Federer".into(),
            "unrelated-password".into(),
            "fixture".into(),
        )
        .unwrap();
    let sg = source.node.0.read().await;
    let source_runtime = sg.as_ref().unwrap();
    let tg = target.node.0.read().await;
    let runtime = tg.as_ref().unwrap();
    let old_account = runtime.account_id().to_owned();
    discover(source_runtime, runtime).await.unwrap();
    let code = source_runtime.start_linking();
    let result = runtime
        .link_device_with_account_access_checked_if(
            source_runtime.user_id(),
            &code,
            |snapshot| {
                preflight(
                    target.root.path(),
                    &target.app,
                    &target.admission,
                    runtime,
                    snapshot,
                )
            },
            |commit| target.admission.authorize_accept(runtime, commit),
        )
        .await;
    assert!(
        matches!(result, Err(NodeError::InvalidInput(ref reason))
            if reason.contains("already belongs to another local user")),
        "the local login name collision must reject the authenticated snapshot"
    );
    let owner = target.admission.lease().owner();
    let account = mesh_talk_core::identity::account_keystore::load(
        &target
            .root
            .path()
            .join("accounts")
            .join(owner)
            .join("account.keystore"),
        "target-password",
    )
    .unwrap();
    assert_eq!(account.account_id(), old_account);
    assert!(
        !target
            .root
            .path()
            .join("users/Messi10/meta/account_login.bin")
            .exists()
    );
    assert!(
        target
            .app
            .auth_service()
            .verify_credentials("Messi10", "target-password")
            .is_ok()
    );
    assert!(
        target
            .app
            .auth_service()
            .verify_credentials("Federer", "unrelated-password")
            .is_ok()
    );
    drop(tg);
    drop(sg);
    target.stop().await;
    source.stop().await;
}

#[tokio::test]
async fn stale_same_owner_lease_cannot_publish_envelope_or_update_session() {
    let fixture = Fixture::new("Federer", "source-password").await;
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    initialize_source(&fixture.app, &fixture.admission, runtime).unwrap();
    let snapshot = runtime.handle().account_access_snapshot().unwrap();
    fixture
        .app
        .auth_service()
        .login("Federer".into(), "source-password".into())
        .unwrap();
    let replacement = fixture.app.session().get().unwrap();
    assert!(
        install(
            fixture.root.path(),
            &fixture.app,
            &fixture.admission,
            runtime,
            &snapshot
        )
        .is_err()
    );
    assert!(
        !fixture
            .root
            .path()
            .join("users/Federer/meta/account_login.bin")
            .exists()
    );
    let after = fixture.app.session().get().unwrap();
    assert_eq!(after.token, replacement.token);
    assert_eq!(
        after.user.account_login_name,
        replacement.user.account_login_name
    );
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn malformed_login_record_cannot_replace_current_credentials() {
    let fixture = Fixture::new("Federer", "source-password").await;
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    for payload in [
        r#"{"version":1,"login_name":"../escape","password":"secret"}"#,
        r#"{"version":2,"login_name":"Federer","password":"secret"}"#,
        r#"{"version":1,"login_name":"Federer","password":" "}"#,
        r#"{"version":1,"login_name":"Federer","password":"secret","extra":true}"#,
    ] {
        runtime
            .handle()
            .publish_account_access_if(payload.as_bytes().to_vec(), |commit| commit())
            .unwrap();
        let snapshot = runtime.handle().account_access_snapshot().unwrap();
        assert!(AccountLogin::decode(&snapshot).is_err());
        assert!(
            install(
                fixture.root.path(),
                &fixture.app,
                &fixture.admission,
                runtime,
                &snapshot
            )
            .is_err()
        );
    }
    assert!(
        !fixture
            .root
            .path()
            .join("users/Federer/meta/account_login.bin")
            .exists()
    );
    assert!(
        fixture
            .app
            .auth_service()
            .verify_credentials("Federer", "source-password")
            .is_ok()
    );
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn reconciliation_shutdown_cancels_waiting_for_auth_serialization() {
    let fixture = Fixture::new("Federer", "source-password").await;
    let app = tauri::test::mock_builder()
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let held_auth = fixture.app.auth_operation.clone().lock_owned().await;
    let (shutdown, mut stopping) = tokio::sync::oneshot::channel();
    let applying = apply_cancellable(
        app.handle().clone(),
        fixture.root.path().to_owned(),
        fixture.app.clone(),
        fixture.node.clone(),
        fixture.admission.clone(),
        Some(&mut stopping),
    );
    tokio::pin!(applying);
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut applying)
            .await
            .is_err()
    );
    shutdown.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), &mut applying)
        .await
        .expect("retirement must not wait for the auth lock")
        .unwrap();
    assert!(fixture.app.auth_operation.try_lock().is_err());
    drop(held_auth);
    fixture.stop().await;
}

#[tokio::test]
async fn reconciliation_shutdown_releases_auth_when_waiting_for_runtime() {
    let fixture = Fixture::new("Federer", "source-password").await;
    let app = tauri::test::mock_builder()
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let held_runtime = fixture.node.0.clone().write_owned().await;
    let (shutdown, mut stopping) = tokio::sync::oneshot::channel();
    let applying = apply_cancellable(
        app.handle().clone(),
        fixture.root.path().to_owned(),
        fixture.app.clone(),
        fixture.node.clone(),
        fixture.admission.clone(),
        Some(&mut stopping),
    );
    tokio::pin!(applying);
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut applying)
            .await
            .is_err()
    );
    shutdown.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), &mut applying)
        .await
        .expect("retirement must cancel runtime admission waiting")
        .unwrap();
    assert!(
        fixture.app.auth_operation.try_lock().is_ok(),
        "cancellation must release its acquired auth lock"
    );
    drop(held_runtime);
    fixture.stop().await;
}

fn all_categories() -> [mesh_talk_core::node::SyncCategory; 5] {
    use mesh_talk_core::node::SyncCategory::*;
    [History, Attachments, Profile, Appearance, Contacts]
}

#[tokio::test]
async fn explicit_full_sync_source_upgrades_intent_without_replacing_proven_credentials() {
    let fixture = Fixture::new("Messi10", "target-password").await;
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    let original = runtime.handle().publish_account_access_if(
        serde_json::to_vec(&serde_json::json!({"version":1,"login_name":"Federer","password":"source-password"})).unwrap(),
        |commit| commit(),
    ).unwrap();
    for category in all_categories() {
        runtime
            .handle()
            .set_device_sync_category(category, true)
            .unwrap();
    }
    initialize_source(&fixture.app, &fixture.admission, runtime).unwrap();
    let upgraded = runtime.handle().account_access_snapshot().unwrap();
    let value: serde_json::Value = serde_json::from_slice(upgraded.payload()).unwrap();
    assert_eq!(value["sync_all"], true);
    assert_eq!(value["login_name"], "Federer");
    assert_eq!(value["password"], "source-password");
    assert!(upgraded.revision() > original.revision());
    initialize_source(&fixture.app, &fixture.admission, runtime).unwrap();
    assert_eq!(
        runtime
            .handle()
            .account_access_snapshot()
            .unwrap()
            .revision(),
        upgraded.revision()
    );
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn legacy_record_without_full_sync_consent_preserves_device_opt_outs() {
    let fixture = Fixture::new("Federer", "source-password").await;
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    let before = runtime.handle().device_sync_policy();
    let snapshot = runtime.handle().publish_account_access_if(
        serde_json::to_vec(&serde_json::json!({"version":1,"login_name":"Federer","password":"source-password"})).unwrap(),
        |commit| commit(),
    ).unwrap();
    install(
        fixture.root.path(),
        &fixture.app,
        &fixture.admission,
        runtime,
        &snapshot,
    )
    .unwrap();
    assert_eq!(runtime.handle().device_sync_policy(), before);
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn applied_full_sync_record_does_not_override_later_manual_opt_outs() {
    let fixture = Fixture::new("Federer", "source-password").await;
    {
        let guard = fixture.node.0.read().await;
        for category in all_categories() {
            guard
                .as_ref()
                .unwrap()
                .handle()
                .set_device_sync_category(category, true)
                .unwrap();
        }
    }
    let snapshot = initialize(&fixture).await;
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    runtime
        .handle()
        .set_device_sync_category(mesh_talk_core::node::SyncCategory::Contacts, false)
        .unwrap();
    let before = fixture.app.session().get().unwrap();
    assert!(
        install(
            fixture.root.path(),
            &fixture.app,
            &fixture.admission,
            runtime,
            &snapshot
        )
        .unwrap()
        .is_none()
    );
    assert!(!runtime.handle().device_sync_policy().contacts);
    assert_eq!(fixture.app.session().get().unwrap().token, before.token);
    assert!(
        fixture
            .app
            .session()
            .matching(fixture.admission.lease(), |_| ())
            .is_ok()
    );
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn corrupt_login_markers_prevent_credential_and_sync_policy_application() {
    let fixture = Fixture::new("MarkerOwner", "source-password").await;
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    let snapshot = runtime
        .handle()
        .publish_account_access_if(
            serde_json::to_vec(&serde_json::json!({
                "version": 1, "login_name":"MarkerOwner", "password":"replacement", "sync_all":true,
            }))
            .unwrap(),
            |commit| commit(),
        )
        .unwrap();
    let owner = fixture.admission.lease().owner();
    let stamp = path(fixture.root.path(), owner, "account-login-applied.json").unwrap();
    let adoption = path(fixture.root.path(), owner, "account-login-adoption.json").unwrap();
    std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
    let before = fixture.app.session().get().unwrap();
    for file in [&stamp, &adoption] {
        std::fs::write(file, b"{").unwrap();
        if file == &stamp {
            assert!(sync_status(fixture.root.path(), owner, runtime).is_err());
        }
        let result = install_with_policy(
            fixture.root.path(),
            &fixture.app,
            &fixture.admission,
            runtime,
            &snapshot,
            |_, _| panic!("corrupt marker admitted a sync policy edit"),
        );
        assert!(matches!(result, Err(CommandError::Io(_))));
        assert_eq!(std::fs::read(file).unwrap(), b"{");
        assert_eq!(
            fixture.app.session().get().unwrap().account_login_password,
            before.account_login_password
        );
        if file == &adoption {
            assert!(!stamp.exists());
        }
        std::fs::remove_file(file).unwrap();
    }
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn partial_full_sync_policy_failure_has_no_applied_stamp_and_retries() {
    let fixture = Fixture::new("Federer", "source-password").await;
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    let snapshot = runtime
        .handle()
        .publish_account_access_if(
            serde_json::to_vec(&serde_json::json!({
                "version": 1, "login_name": "Federer", "password": "source-password", "sync_all": true,
            }))
            .unwrap(),
            |commit| commit(),
        )
        .unwrap();
    let before = fixture.app.session().get().unwrap();
    let mut calls = 0;
    let failed = install_with_policy(
        fixture.root.path(),
        &fixture.app,
        &fixture.admission,
        runtime,
        &snapshot,
        |category, enabled| {
            calls += 1;
            if calls == 3 {
                return Err(CommandError::Io("injected policy write failure".into()));
            }
            fixture.admission.checked(runtime, || {
                runtime
                    .handle()
                    .set_device_sync_category(category, enabled)
                    .map_err(CommandError::from)
            })
        },
    );
    assert!(failed.is_err());
    assert!(runtime.handle().device_sync_policy().attachments);
    assert!(!runtime.handle().device_sync_policy().contacts);
    let stamp_path = path(
        fixture.root.path(),
        fixture.admission.lease().owner(),
        "account-login-applied.json",
    )
    .unwrap();
    assert!(
        !stamp_path.exists(),
        "partial policy writes cannot acknowledge the revision"
    );
    assert!(
        install(
            fixture.root.path(),
            &fixture.app,
            &fixture.admission,
            runtime,
            &snapshot,
        )
        .unwrap()
        .is_some()
    );
    let applied: Applied = crate::config_store::read_account(&stamp_path).unwrap();
    assert_eq!(applied.revision, snapshot.revision());
    let policy = runtime.handle().device_sync_policy();
    assert!(
        policy.history
            && policy.attachments
            && policy.profile
            && policy.appearance
            && policy.contacts
    );
    assert_eq!(fixture.app.session().get().unwrap().token, before.token);
    assert!(
        fixture
            .app
            .session()
            .matching(fixture.admission.lease(), |_| ())
            .is_ok()
    );
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn login_sync_status_distinguishes_received_from_installed_without_credentials() {
    let fixture = Fixture::new("Federer", "private fixture login password").await;
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    let empty = sync_status(
        fixture.root.path(),
        fixture.admission.lease().owner(),
        runtime,
    )
    .unwrap();
    assert_eq!(empty.available_revision, None);
    assert_eq!(empty.applied_revision, None);
    initialize_source(&fixture.app, &fixture.admission, runtime).unwrap();
    let received = sync_status(
        fixture.root.path(),
        fixture.admission.lease().owner(),
        runtime,
    )
    .unwrap();
    assert!(received.available_revision.is_some());
    assert_eq!(
        received.applied_revision, None,
        "received credentials are not yet installed"
    );
    let snapshot = runtime.handle().account_access_snapshot().unwrap();
    install(
        fixture.root.path(),
        &fixture.app,
        &fixture.admission,
        runtime,
        &snapshot,
    )
    .unwrap();
    let installed = sync_status(
        fixture.root.path(),
        fixture.admission.lease().owner(),
        runtime,
    )
    .unwrap();
    assert_eq!(installed.available_revision, installed.applied_revision);
    let public = serde_json::to_string(&installed).unwrap();
    assert!(!public.contains("private fixture login password"));
    assert!(!public.contains("Federer"));
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn explicit_joiner_category_choices_override_source_full_sync_default() {
    let fixture = Fixture::new("Federer", "target-password").await;
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    runtime
        .handle()
        .set_device_sync_category(SyncCategory::History, false)
        .unwrap();
    let chosen = runtime.handle().device_sync_policy();
    let snapshot = runtime.handle().publish_account_access_if(
        serde_json::to_vec(&serde_json::json!({"version":1,"login_name":"Federer","password":"source-password","sync_all":true})).unwrap(),
        |commit| commit(),
    ).unwrap();
    preflight(
        fixture.root.path(),
        &fixture.app,
        &fixture.admission,
        runtime,
        &snapshot,
    )
    .unwrap();
    install(
        fixture.root.path(),
        &fixture.app,
        &fixture.admission,
        runtime,
        &snapshot,
    )
    .unwrap();
    assert_eq!(
        runtime.handle().device_sync_policy(),
        chosen,
        "mandatory shared login must not override the joining user's explicit category consent"
    );
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn actual_totp_recovery_export_checks_enrollment_after_picker_and_writes_only_codes() {
    use crate::account_security::{mutate, save_pending_recovery};
    let fixture = Fixture::new("totp-export", "private-password").await;
    let owner = fixture.admission.lease().owner().to_owned();
    let save = |picker: Picker| {
        save_pending_recovery(
            owner.clone(),
            fixture.app.clone(),
            fixture.node.clone(),
            picker,
        )
    };
    type Picker = Box<dyn FnOnce() -> Option<tauri_plugin_dialog::FilePath> + Send>;
    use tauri::Manager;
    let shell = tauri::test::mock_builder()
        .manage(fixture.app.clone())
        .manage(fixture.node.clone())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let unavailable = crate::account_security::account_totp_save_recovery(
        owner.clone(),
        shell.handle().clone(),
        shell.state(),
        shell.state(),
    )
    .await
    .unwrap_err();
    assert!(unavailable.to_string().contains("Enrollment expired"));
    fixture.app.app_lock().set_identity_verifier(|| Ok(()));
    let setup = mutate(
        owner.clone(),
        None,
        None,
        0,
        fixture.app.clone(),
        fixture.node.clone(),
    )
    .await
    .unwrap();
    assert!(!save(Box::new(|| None)).await.unwrap());
    let output = fixture.root.path().join("recovery.txt");
    let choose = || {
        let path = output.clone();
        Box::new(move || Some(path.into())) as Picker
    };
    let missing = fixture.root.path().join("missing").join("codes.txt");
    assert!(save(Box::new(move || Some(missing.into()))).await.is_err());
    assert!(!output.exists());
    assert!(save(choose()).await.unwrap());
    let text = std::fs::read_to_string(&output).unwrap();
    let codes: Vec<String> = serde_json::from_value(setup["recovery_codes"].clone()).unwrap();
    assert_eq!(text.lines().skip(3).collect::<Vec<_>>(), codes);
    assert!(!text.contains(setup["manual_seed"].as_str().unwrap()));
    let app = fixture.app.clone();
    let path = output.clone();
    std::fs::write(&output, "preserve").unwrap();
    assert!(
        save(Box::new(move || {
            app.session().clear();
            Some(path.into())
        }))
        .await
        .is_err()
    );
    assert_eq!(std::fs::read_to_string(output).unwrap(), "preserve");
    fixture.stop().await;
}

#[tokio::test]
async fn actual_totp_begin_preparation_does_not_block_logout_or_release_stale_secrets() {
    let fixture = Fixture::new("totp-stalled-begin", "private-password").await;
    fixture.app.app_lock().set_identity_verifier(|| Ok(()));
    let owner = fixture.admission.lease().owner().to_owned();
    let (entered, started) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    crate::account_security::PREPARATION_PAUSES
        .lock()
        .unwrap()
        .insert(owner.clone(), (entered, resume));
    let app = fixture.app.clone();
    let node = fixture.node.clone();
    let task = tokio::spawn(crate::account_security::mutate(
        owner, None, None, 0, app, node,
    ));
    tokio::task::spawn_blocking(move || started.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let session = fixture.app.session().clone();
    let logout = tokio::task::spawn_blocking(move || session.clear());
    let progressed = tokio::time::timeout(Duration::from_secs(2), logout).await;
    release.send(()).unwrap();
    assert!(
        task.await.unwrap().is_err(),
        "stale begin must not return seed or recovery codes"
    );
    assert!(
        progressed.is_ok(),
        "logout must complete while preparation is stalled"
    );
    assert!(fixture.app.totp_pending.lock().unwrap().is_none());
    fixture.stop().await;
}

#[tokio::test]
async fn actual_totp_disable_preparation_rejects_logout_without_consuming_recovery() {
    use sha2::{Digest, Sha256};
    let fixture = Fixture::new("totp-stalled-disable", "private-password").await;
    fixture.app.app_lock().set_identity_verifier(|| Ok(()));
    let manager = fixture.app.auth_service().identity_manager();
    let mut security = manager
        .export_account_security("totp-stalled-disable", "private-password")
        .unwrap();
    security.generation = 1;
    security.totp = Some(mesh_talk_core::identity::account_security::TotpEnrollment {
        secret: [7; 20],
        recovery_hashes: vec![Sha256::digest(b"recovery-proof").into()],
    });
    manager
        .import_account_security("totp-stalled-disable", "private-password", 0, security)
        .unwrap();
    let owner = fixture.admission.lease().owner().to_owned();
    let (entered, started) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    crate::account_security::PREPARATION_PAUSES
        .lock()
        .unwrap()
        .insert(owner.clone(), (entered, resume));
    let task = tokio::spawn(crate::account_security::mutate(
        owner,
        None,
        Some("recovery-proof".into()),
        2,
        fixture.app.clone(),
        fixture.node.clone(),
    ));
    tokio::task::spawn_blocking(move || started.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let session = fixture.app.session().clone();
    let progressed = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || session.clear()),
    )
    .await;
    release.send(()).unwrap();
    assert!(task.await.unwrap().is_err());
    assert!(progressed.is_ok());
    let state = manager
        .export_account_security("totp-stalled-disable", "private-password")
        .unwrap();
    assert_eq!(state.generation, 1);
    assert!(state.totp.is_some());
    assert!(state.consumed_recovery.is_empty());
    fixture.stop().await;
}

#[tokio::test]
async fn actual_totp_confirm_preparation_cannot_commit_after_logout() {
    let fixture = Fixture::new("totp-stalled-confirm", "private-password").await;
    fixture.app.app_lock().set_identity_verifier(|| Ok(()));
    let owner = fixture.admission.lease().owner().to_owned();
    crate::account_security::mutate(
        owner.clone(),
        None,
        None,
        0,
        fixture.app.clone(),
        fixture.node.clone(),
    )
    .await
    .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let code = {
        let pending = fixture.app.totp_pending.lock().unwrap();
        let secret = pending.as_ref().unwrap().enrollment.secret.as_ref();
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
        let tag = ring::hmac::sign(&key, &(now / 30).to_be_bytes());
        let bytes = tag.as_ref();
        let offset = (bytes[19] & 15) as usize;
        let value = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
        format!("{:06}", value % 1_000_000)
    };
    let (entered, started) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    crate::account_security::PREPARATION_PAUSES
        .lock()
        .unwrap()
        .insert(owner.clone(), (entered, resume));
    let task = tokio::spawn(crate::account_security::mutate(
        owner,
        None,
        Some(code),
        1,
        fixture.app.clone(),
        fixture.node.clone(),
    ));
    tokio::task::spawn_blocking(move || started.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let session = fixture.app.session().clone();
    let progressed = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || session.clear()),
    )
    .await;
    release.send(()).unwrap();
    assert!(task.await.unwrap().is_err());
    assert!(progressed.is_ok());
    let state = fixture
        .app
        .auth_service()
        .identity_manager()
        .export_account_security("totp-stalled-confirm", "private-password")
        .unwrap();
    assert_eq!(state.generation, 0);
    assert!(state.totp.is_none());
    fixture.stop().await;
}

#[tokio::test]
async fn totp_retry_unknown_published_policy_reports_pending_without_replacement() {
    let fixture = Fixture::new("totp-unknown-source", "private-password").await;
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    let snapshot = runtime
        .handle()
        .publish_account_access_if(
            serde_json::to_vec(&serde_json::json!({
                "version":1, "login_name":"totp-unknown-source", "password":"private-password",
                "security":{"version":255,"generation":1,"totp":null}
            }))
            .unwrap(),
            |commit| commit(),
        )
        .unwrap();
    drop(guard);
    fixture.app.app_lock().set_identity_verifier(|| Ok(()));
    let result = crate::account_security::mutate(
        fixture.admission.lease().owner().into(),
        None,
        None,
        4,
        fixture.app.clone(),
        fixture.node.clone(),
    )
    .await
    .unwrap();
    assert_eq!(result["sync_pending"], true);
    let guard = fixture.node.0.read().await;
    assert_eq!(
        guard
            .as_ref()
            .unwrap()
            .handle()
            .account_access_snapshot()
            .unwrap()
            .revision(),
        snapshot.revision()
    );
    drop(guard);
    assert!(
        fixture
            .app
            .auth_service()
            .identity_manager()
            .export_account_security("totp-unknown-source", "private-password")
            .unwrap()
            .totp
            .is_none()
    );
    fixture.stop().await;
}

#[tokio::test]
async fn actual_totp_begin_preparation_does_not_block_app_lock_or_release_stale_secrets() {
    let fixture = Fixture::new("totp-stalled-lock", "private-password").await;
    fixture.app.app_lock().set_identity_verifier(|| Ok(()));
    let owner = fixture.admission.lease().owner().to_owned();
    let (entered, started) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    crate::account_security::PREPARATION_PAUSES
        .lock()
        .unwrap()
        .insert(owner.clone(), (entered, resume));
    let app = fixture.app.clone();
    let node = fixture.node.clone();
    let task = tokio::spawn(crate::account_security::mutate(
        owner, None, None, 0, app, node,
    ));
    tokio::task::spawn_blocking(move || started.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    let app = fixture.app.clone();
    let lock = tokio::task::spawn_blocking(move || {
        use tauri::Manager;
        let host = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        host.manage(app.app_lock().clone());
        host.manage(app);
        crate::app_lock::lock_app(host.state(), host.state()).unwrap();
    });
    let progressed = tokio::time::timeout(Duration::from_secs(2), lock).await;
    release.send(()).unwrap();
    assert!(
        task.await.unwrap().is_err(),
        "stale begin must not return seed or recovery codes"
    );
    assert!(
        progressed.is_ok(),
        "app lock must complete while preparation is stalled"
    );
    assert!(fixture.app.totp_pending.lock().unwrap().is_none());
    fixture.stop().await;
}

#[tokio::test]
async fn totp_equal_generation_conflicting_signed_policy_preserves_local_state() {
    let fixture = Fixture::new("totp-conflict", "private-password").await;
    let manager = fixture.app.auth_service().identity_manager();
    let mut local = manager
        .export_account_security("totp-conflict", "private-password")
        .unwrap();
    local.generation = 1;
    local.totp = Some(mesh_talk_core::identity::account_security::TotpEnrollment {
        secret: [7; 20],
        recovery_hashes: vec![],
    });
    manager
        .import_account_security("totp-conflict", "private-password", 0, local)
        .unwrap();
    let before = serde_json::to_vec(
        &manager
            .export_account_security("totp-conflict", "private-password")
            .unwrap(),
    )
    .unwrap();
    let session = fixture.app.session().get().unwrap();
    let guard = fixture.node.0.read().await;
    let runtime = guard.as_ref().unwrap();
    let payload = serde_json::json!({
        "version":1, "login_name":"totp-conflict", "password":"private-password",
        "security":{"version":1,"generation":1,"totp":{"secret":vec![8;20],"recovery_hashes":[]}}
    });
    let snapshot = runtime
        .handle()
        .publish_account_access_if(serde_json::to_vec(&payload).unwrap(), |commit| commit())
        .unwrap();
    assert!(
        install(
            fixture.root.path(),
            &fixture.app,
            &fixture.admission,
            runtime,
            &snapshot
        )
        .is_err()
    );
    assert_eq!(
        serde_json::to_vec(
            &manager
                .export_account_security("totp-conflict", "private-password")
                .unwrap()
        )
        .unwrap(),
        before
    );
    assert_eq!(fixture.app.session().get().unwrap().token, session.token);
    drop(guard);
    fixture.stop().await;
}

#[tokio::test]
async fn linked_adoption_only_treats_a_missing_record_as_optional() {
    let root = tempfile::tempdir().unwrap();
    let owner = "owner";
    let file = path(root.path(), owner, "account-login-adoption.json").unwrap();
    let read = || adoption_target(root.path(), owner);
    assert_eq!(read().await.unwrap(), None);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    for invalid in [
        "{",
        r#"{"previous_account":"old","device":"device"}"#,
        r#"{"previous_account":"old","next_account":"","device":"device"}"#,
    ] {
        std::fs::write(&file, invalid).unwrap();
        assert!(matches!(read().await, Err(CommandError::Io(_))));
    }
    std::fs::write(
        &file,
        r#"{"previous_account":"old","next_account":"new","device":"device"}"#,
    )
    .unwrap();
    assert_eq!(read().await.unwrap().as_deref(), Some("new"));
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(matches!(read().await, Err(CommandError::Io(_))));
}

#[tokio::test]
async fn actual_totp_identity_retry_and_confirm() {
    use crate::account_security::mutate;
    use crate::commands::CommandError;
    let fixture = Fixture::new("totp-password-retry", "private-password").await;
    let action = |password: Option<&str>, code: Option<String>, kind| {
        mutate(
            fixture.admission.lease().owner().to_owned(),
            password.map(str::to_owned),
            code,
            kind,
            fixture.app.clone(),
            fixture.node.clone(),
        )
    };
    #[cfg(not(target_os = "macos"))]
    {
        assert!(matches!(
            action(None, None, 0).await,
            Err(CommandError::AuthenticationRequired(_))
        ));
        assert!(matches!(
            action(Some("wrong-password"), None, 0).await,
            Err(CommandError::Auth(_))
        ));
    }
    assert!(matches!(
        action(None, Some("123456".into()), 1).await,
        Err(CommandError::EnrollmentExpired(_))
    ));
    #[cfg(target_os = "macos")]
    fixture.app.app_lock().set_identity_verifier(|| Ok(()));
    let setup = action(Some("private-password"), None, 0).await.unwrap();
    assert!(
        setup["otpauth_uri"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/")
    );
    let step = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 30;
    let code = {
        let slot = fixture.app.totp_pending.lock().unwrap();
        let secret = slot.as_ref().unwrap().enrollment.secret.as_ref();
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
        let tag = ring::hmac::sign(&key, &step.to_be_bytes());
        let bytes = tag.as_ref();
        let offset = (bytes[19] & 15) as usize;
        let value = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
        format!("{:06}", value % 1_000_000)
    };
    assert!(matches!(
        action(None, Some("invalid".into()), 1).await,
        Err(CommandError::InvalidEnrollmentCode(_))
    ));
    action(None, Some(code.clone()), 1).await.unwrap();
    assert!(matches!(
        action(None, Some(code), 1).await,
        Err(CommandError::EnrollmentExpired(_))
    ));
    assert!(
        fixture
            .app
            .auth_service()
            .identity_manager()
            .export_account_security("totp-password-retry", "private-password")
            .unwrap()
            .totp
            .is_some()
    );
    #[cfg(target_os = "macos")]
    fixture.app.app_lock().set_identity_verifier(|| Ok(()));
    assert!(matches!(
        action(Some("private-password"), None, 0).await,
        Err(CommandError::TotpAlreadyEnabled(_))
    ));
    fixture.stop().await;
}
