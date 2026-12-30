use super::*;
use crate::{
    app_lock::AppLock,
    chat_commands::{NodeState, RuntimeAuthority},
    embedded_tailscale::Request,
    services::user::User,
    state::SessionState,
};
use mesh_talk_core::identity::device::DeviceIdentity;
use tokio::sync::mpsc;

fn fixture() -> (
    tempfile::TempDir,
    SessionState,
    User,
    Service,
    mpsc::UnboundedReceiver<mesh_talk_core::node::ReceivedDm>,
) {
    let tmp = tempfile::tempdir().unwrap();
    let session = SessionState::default();
    let user = User {
        user_id: "owner".into(),
        name: "owner".into(),
        account_login_name: None,
        display_name: "owner".into(),
        address: "local".into(),
        created_at: 0,
        last_seen: 0,
        is_online: true,
    };
    let lease = session.publish("first".into(), user.clone(), "pw".into());
    let auth = Authority {
        runtime: RuntimeAuthority::request(session.clone(), lease, NodeState::empty()).unwrap(),
        lock: AppLock::default(),
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let node = Node::open(
        DeviceIdentity::generate(),
        Default::default(),
        tx,
        mpsc::unbounded_channel().0,
        mpsc::unbounded_channel().0,
        &tmp.path().join("events"),
        &tmp.path().join("sent"),
        "pw",
    )
    .unwrap();
    let file =
        super::super::profile::path(tmp.path(), "owner", &node.account_id(), &node.user_id())
            .unwrap();
    let service = Service::new(file, node, auth, "invalid-helper-digest");
    (tmp, session, user, service, rx)
}

#[tokio::test]
async fn recovery_failure_preserves_control_and_stale_writers_cannot_restore_grants() {
    let (_tmp, session, user, mut service, _rx) = fixture();
    let revision = service.auth.lock.authorization_revision().unwrap();
    assert!(!service.recover().await);
    let mut p = Profile::default();
    p.add(
        &"a".repeat(64),
        TailscalePin {
            peer: "peer".into(),
            device: "device".into(),
            fingerprint: "b".repeat(64),
        },
    )
    .unwrap();
    p.enabled = true;
    p.configured = true;
    service.save(&p, revision).await.unwrap();
    assert!(service.recover().await);
    let view = service.apply(Action::Status, revision).await.unwrap();
    assert_eq!(view.state, "Error");
    assert!(!view.bindings[0].active);
    let view = service.apply(Action::Disconnect, revision).await.unwrap();
    assert!(!view.enabled && view.enrolled);
    assert_eq!(view.bindings.len(), 1);
    assert!(!service.recover().await);
    // Failed remote logout still removes local grants and automatic recovery.
    assert!(service.apply(Action::Logout, revision).await.is_err());
    let saved = service.load().await.unwrap();
    assert!(saved.pins.is_empty() && !saved.enabled);
    session.publish("next".into(), user, "pw".into());
    assert!(service.save(&p, revision).await.is_err());
    assert!(!service.load().await.unwrap().enabled);
}

async fn request(tx: &mpsc::Sender<Request>, revision: u64, action: Action) -> View {
    let (reply, result) = tokio::sync::oneshot::channel();
    tx.send(Request {
        action,
        revision,
        reply,
    })
    .await
    .unwrap();
    result.await.unwrap().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run the desktop check with the isolated Go control server"]
async fn desktop_recovers_idle_child_and_reuses_pins() {
    tokio::time::timeout(Duration::from_secs(60), check_recovery())
        .await
        .unwrap();
}

async fn check_recovery() {
    use mesh_talk_core::discovery::DiscoveryVisibility;
    let control = std::env::var("MESH_TSNET_TEST_CONTROL").unwrap();
    assert!(control.starts_with("http://127.0.0.1:"));
    let marker = PathBuf::from(std::env::var_os("MESH_TSNET_EXIT_MARKER").unwrap());
    let binary = PathBuf::from(std::env::var_os("MESH_TSNET_TEST_CHILD").unwrap());
    let (left, _session, _user, mut service, _rx) = fixture();
    let (right, _, _, other, mut inbox) = fixture();
    let a = service.node.clone();
    let b = other.node;
    let pa = a.signed_announce("left", 47480);
    let pb = b.signed_announce("right", 47480);
    for (node, dir, proof) in [(&a, &left, &pa), (&b, &right, &pb)] {
        node.configure_privacy(
            dir.path(),
            "pw",
            proof,
            Arc::new(DiscoveryVisibility::new(true)),
        )
        .unwrap();
    }
    let revision = service.auth.lock.authorization_revision().unwrap();
    service.fixture = Some((binary, control.clone()));
    let mut peer = EmbeddedTailscale::start(
        std::path::Path::new(&std::env::var_os("MESH_TSNET_HELPER").unwrap()),
        right.path(),
        "mesh-right",
        &control,
    )
    .await
    .unwrap();
    let mut view = service.apply(Action::Connect, revision).await.unwrap();
    let (local_id, remote_id) = loop {
        let remote = peer.status().await.unwrap();
        if let Some(local) = &view.network
            && local.peers.iter().any(|p| p.id == remote.id)
            && remote.peers.iter().any(|p| p.id == local.id)
        {
            break (local.id.clone(), remote.id);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        view = service.apply(Action::Status, revision).await.unwrap();
    };
    let mut remote = b.attach_tailscale(peer).await.unwrap();
    remote.bind(&local_id, &pa).await.unwrap();
    // Supply a separately verified announcement, then use the desktop command
    // to create the durable authorization against that exact device.
    let Some(Network::Attached(manager)) = &mut service.network else {
        panic!("not attached")
    };
    manager.bind(&remote_id, &pb).await.unwrap();
    assert!(manager.unbind(&remote_id));
    let pin = TailscalePin::new(&remote_id, &pb).unwrap();
    let scope = view.scope;
    let probe = |scope: String| Action::Probe {
        peer: remote_id.clone(),
        device: pin.device.clone(),
        scope,
    };
    assert!(service.apply(probe(scope.clone()), revision).await.is_err());
    let bound = service
        .apply(
            Action::Bind {
                peer: remote_id.clone(),
                device: pin.device.clone(),
                scope: scope.clone(),
                fingerprint: pin.fingerprint,
            },
            revision,
        )
        .await
        .unwrap();
    assert!(bound.bindings[0].active);
    assert!(
        service
            .apply(probe("stale".into()), revision)
            .await
            .is_err()
    );
    let tested = service.apply(probe(scope.clone()), revision).await.unwrap();
    assert!(
        tested.bindings[0]
            .path
            .as_ref()
            .unwrap()
            .latency_ms
            .is_some()
    );
    assert!(
        service
            .apply(Action::Status, revision)
            .await
            .unwrap()
            .bindings[0]
            .path
            .is_none()
    );
    let (tx, mut queue) = mpsc::channel(2);
    let owner = tokio::spawn(async move {
        service.run(&mut queue).await;
    });
    assert!(request(&tx, revision, Action::Status).await.bindings[0].active);
    std::fs::write(&marker, []).unwrap();
    // Only the process supervisor can trigger recovery. No UI command or
    // status request is issued until a fresh child has claimed the profile.
    while !marker.with_extension("restarted").exists() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    loop {
        if a.send_dm(&b.user_id(), b"after crash").await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(inbox.recv().await.unwrap().text, b"after crash");
    let recovered = request(&tx, revision, Action::Status).await;
    assert_eq!(recovered.scope, scope);
    assert_eq!(recovered.network.unwrap().id, local_id);
    assert!(recovered.bindings[0].active);
    let stopped = request(&tx, revision, Action::Disconnect).await;
    assert!(!stopped.enabled && !stopped.bindings[0].active);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(
        request(&tx, revision, Action::Status).await.state,
        "Stopped"
    );
    assert_eq!(
        std::fs::metadata(marker.with_extension("starts"))
            .unwrap()
            .len(),
        2
    );
    drop(tx);
    owner.await.unwrap();
    remote.stop().await.unwrap();
}
