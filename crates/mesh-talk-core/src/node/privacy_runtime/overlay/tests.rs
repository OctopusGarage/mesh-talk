use super::{NodeError, SessionError};
use crate::discovery::Roster;
use crate::eventlog::LogError;
use crate::identity::device::DeviceIdentity;
use crate::node::{Node, OverlaySync, ReceivedDm};
use std::sync::{Arc, Mutex};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::{Duration, timeout},
};

pub(super) fn open(path: &std::path::Path) -> (Arc<Node>, mpsc::UnboundedReceiver<ReceivedDm>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let node = Node::open(
        DeviceIdentity::generate(),
        Arc::new(Mutex::new(Roster::default())),
        tx,
        mpsc::unbounded_channel().0,
        mpsc::unbounded_channel().0,
        &path.join("events"),
        &path.join("sent"),
        "pw",
    )
    .unwrap();
    configure(&node, path);
    (node, rx)
}

fn configure(node: &Node, path: &std::path::Path) {
    node.configure_privacy(
        path,
        "pw",
        &node.signed_announce("device", 47480),
        Arc::new(crate::discovery::visibility::DiscoveryVisibility::new(true)),
    )
    .unwrap();
}

pub(super) async fn pair() -> (TcpStream, TcpStream) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (out, inc) = tokio::join!(TcpStream::connect(l.local_addr().unwrap()), l.accept());
    (out.unwrap(), inc.unwrap().0)
}

pub(super) async fn exchange(
    a: &Arc<Node>,
    b: &Arc<Node>,
    rx: &mut mpsc::UnboundedReceiver<ReceivedDm>,
    sockets: (TcpStream, TcpStream),
    body: &[u8],
) {
    let target = b.identity.public();
    let sender = a.identity.public();
    let (client, server) = sockets;
    let (sync, serve) = Box::pin(timeout(Duration::from_secs(15), async {
        tokio::join!(
            a.send_overlay_dm(client, &target, body),
            b.serve_overlay(server, &sender)
        )
    }))
    .await
    .unwrap();
    assert!(sync.unwrap().remote_stored);
    serve.unwrap();
    let received = timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received.text, body);
    assert_eq!(received.from, sender.user_id());
    for node in [a, b] {
        assert!(node.roster.lock().unwrap().peers().is_empty());
        assert_eq!(node.preferred_routes.lock().unwrap().len(), 0);
    }
}

#[tokio::test]
async fn pinned_overlay_delivers_without_importing_local_addresses() {
    let dir = tempfile::tempdir().unwrap();
    let (a, mut ar) = open(&dir.path().join("a"));
    let (b, mut br) = open(&dir.path().join("b"));
    exchange(&a, &b, &mut br, pair().await, b"hello").await;
    exchange(&b, &a, &mut ar, pair().await, b"reply").await;
    assert!(br.try_recv().is_err());
}

#[tokio::test]
async fn both_sides_require_the_pinned_mesh_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (a, _) = open(&dir.path().join("a"));
    let (b, mut br) = open(&dir.path().join("b"));
    let wrong = DeviceIdentity::generate().public();
    for (target, source) in [
        (wrong.clone(), a.identity.public()),
        (b.identity.public(), wrong),
    ] {
        let (out, inc) = pair().await;
        let (sent, accepted) = tokio::join!(
            a.send_overlay_dm(out, &target, b"secret"),
            b.serve_overlay(inc, &source)
        );
        assert!(sent.is_err());
        assert!(accepted.is_err() || target != b.identity.public());
        assert!(br.try_recv().is_err());
    }
    exchange(&a, &b, &mut br, pair().await, b"recovered").await;
}

async fn networks(
    dir: &tempfile::TempDir,
) -> (
    mesh_talk_tailscale::Node,
    mesh_talk_tailscale::Node,
    String,
    String,
) {
    use mesh_talk_tailscale::Node as Embedded;
    use std::path::PathBuf;
    let helper = PathBuf::from(std::env::var_os("MESH_TSNET_HELPER").unwrap());
    let control = std::env::var("MESH_TSNET_TEST_CONTROL").unwrap();
    assert!(control.starts_with("http://127.0.0.1:"));
    let mut left = Embedded::start(&helper, &dir.path().join("left"), "mesh-left", &control)
        .await
        .unwrap();
    let mut right = Embedded::start(&helper, &dir.path().join("right"), "mesh-right", &control)
        .await
        .unwrap();
    let (lid, rid) = timeout(Duration::from_secs(20), async {
        loop {
            let l = left.status().await.unwrap();
            let r = right.status().await.unwrap();
            if !l.id.is_empty()
                && !r.id.is_empty()
                && l.peers.iter().any(|p| p.id == r.id)
                && r.peers.iter().any(|p| p.id == l.id)
            {
                break (l.id, r.id);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    (left, right, lid, rid)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run tools/mesh-talk-net-tailscale/check.test.mjs with a local control server"]
async fn mesh_messages_over_two_tsnet_processes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut left, mut right, lid, rid) = networks(&dir).await;
    let (a, mut ar) = open(&dir.path().join("a"));
    let (b, mut br) = open(&dir.path().join("b"));
    assert!(left.dial_mesh("127.0.0.1").await.is_err());
    right.listen_mesh(&lid).await.unwrap();
    let sockets = tokio::try_join!(left.dial_mesh(&rid), right.accept_mesh()).unwrap();
    exchange(&a, &b, &mut br, sockets, b"through tsnet").await;
    left.listen_mesh(&rid).await.unwrap();
    let sockets = tokio::try_join!(right.dial_mesh(&lid), left.accept_mesh()).unwrap();
    exchange(&b, &a, &mut ar, sockets, b"encrypted reply").await;
    right.listen_mesh(&lid).await.unwrap();
    let (mut outgoing, _incoming) =
        tokio::try_join!(left.dial_mesh(&rid), right.accept_mesh()).unwrap();
    right.logout().await.unwrap();
    use tokio::io::AsyncReadExt;
    let mut byte = [0u8; 1];
    let closed = timeout(Duration::from_secs(5), outgoing.read(&mut byte))
        .await
        .unwrap();
    assert!(!matches!(closed, Ok(1..)));
    left.stop().await.unwrap();
}

#[tokio::test]
async fn private_overlay_needs_permission_and_keeps_signed_proofs_without_routes() {
    let dir = tempfile::tempdir().unwrap();
    let (a, _) = open(&dir.path().join("a"));
    let (b, mut br) = open(&dir.path().join("b"));
    b.set_invisible(true).await.unwrap();
    let (out, inc) = pair().await;
    let target = b.identity.public();
    let sender = a.identity.public();
    let (sent, accepted) = tokio::join!(
        a.send_overlay_dm(out, &target, b"denied"),
        b.serve_overlay(inc, &sender)
    );
    assert!(sent.is_err() && accepted.is_err());
    assert!(br.try_recv().is_err());
    // Manual authorization requires an independently verified account proof.
    b.remember_authenticated_peer(&sender, Some(&a.signed_announce("a", 47480)), None)
        .unwrap();
    b.set_allowed(&a.account_id(), true).await.unwrap();
    exchange(&a, &b, &mut br, pair().await, b"permitted").await;
    for (node, other) in [(&a, &b), (&b, &a)] {
        let state = node.privacy.state.read().unwrap();
        let state = state.as_ref().unwrap();
        assert_eq!(
            state.proofs.account_for(&other.identity.public()),
            Some(other.account_id())
        );
        assert!(state.routes.routes().is_empty());
    }
}

#[tokio::test]
async fn overlay_reconciles_existing_group_messages() {
    let dir = tempfile::tempdir().unwrap();
    let (a, _) = open(&dir.path().join("a"));
    let (tx, mut group_rx) = mpsc::unbounded_channel();
    let b = Node::open(
        DeviceIdentity::generate(),
        Arc::new(Mutex::new(Roster::default())),
        mpsc::unbounded_channel().0,
        tx,
        mpsc::unbounded_channel().0,
        &dir.path().join("b/events"),
        &dir.path().join("b/sent"),
        "pw",
    )
    .unwrap();
    configure(&b, &dir.path().join("b"));
    let target = b.identity.public();
    let sender = a.identity.public();
    let group = a
        .create_channel("overlay", vec![target.clone()])
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut runtime =
        crate::node::test_support::IndependentPeerRuntime::start_multithreaded(b.clone(), listener)
            .await;
    let mut sender_runtime =
        crate::node::test_support::IndependentPeerRuntime::start_multithreaded(
            a.clone(),
            TcpListener::bind("127.0.0.1:0").await.unwrap(),
        )
        .await;
    runtime.launch();
    sender_runtime.launch();
    // Membership and the message each have their own bounded reconciliation.
    // A successful turn may still require another stream in either direction.
    for send_message in [false, true] {
        if send_message {
            b.await_channel_metadata(group).await.unwrap();
            assert_eq!(b.channel_members(group).len(), 2);
            a.send_channel_message(group, b"private group")
                .await
                .unwrap();
        }
        for turn in 1..=12 {
            let (out, inc) = pair().await;
            let (synced, served) = tokio::join!(
                a.sync_overlay(out, &target, group),
                b.serve_overlay(inc, &sender)
            );
            // Applying membership can invalidate the other half of a turn.
            // Both sockets have been discarded. Only retry a confirmed stale
            // projection, never treat that exchange as completed.
            let stale = |error: &NodeError| {
                matches!(
                    error,
                    NodeError::Session(SessionError::Store(LogError::StaleCursor))
                )
            };
            if synced.as_ref().is_err_and(stale) || served.as_ref().is_err_and(stale) {
                assert!(turn < 12, "group projection did not stabilize");
                continue;
            }
            served.unwrap();
            match synced.unwrap() {
                OverlaySync::Complete => break,
                OverlaySync::More => assert!(turn < 12, "small group did not converge"),
                OverlaySync::Limited => panic!("small group hit a policy limit"),
            }
        }
    }
    let message = timeout(Duration::from_secs(5), async {
        loop {
            let message = group_rx.recv().await.unwrap();
            if !message.reception_only {
                return message;
            }
        }
    })
    .await;
    runtime.stop().await;
    sender_runtime.stop().await;
    let message = message.unwrap();
    assert_eq!(message.text, b"private group");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run tools/mesh-talk-net-tailscale/check.test.mjs with a local control server"]
async fn managed_delivery_over_two_tsnet_processes() {
    use crate::node::{MessageRoute, conversation::dm_conversation_id};
    let dir = tempfile::tempdir().unwrap();
    let (left, right, lid, rid) = networks(&dir).await;
    let (a, mut ar) = open(&dir.path().join("a"));
    let (b, mut br) = open(&dir.path().join("b"));
    let pa = a.signed_announce("a", 47480);
    let pb = b.signed_announce("b", 47480);
    let mut left = a.attach_tailscale(left).await.unwrap();
    let mut right = b.attach_tailscale(right).await.unwrap();
    assert_eq!(left.refresh().await.unwrap().id, lid);
    assert!(left.bind("127.0.0.1", &pb).await.is_err());
    assert!(left.probe_path(&rid, &pb.user_id).await.is_err());
    assert!(left.bind(&rid, &pa).await.is_err());
    assert!(a.send_dm(&b.user_id(), b"unbound").await.is_err());
    left.bind(&rid, &pb).await.unwrap();
    left.bind(&rid, &pb).await.unwrap();
    assert_eq!(left.bindings().len(), 1);
    assert!(left.probe_path(&rid, &pa.user_id).await.is_err());
    let conv = dm_conversation_id(&pa.public(), &pb.public());
    assert!(a.sync_auto(&pb.public(), conv).await.is_err());
    right.bind(&lid, &pa).await.unwrap();
    let (path, _) = a.sync_auto(&pb.public(), conv).await.unwrap();
    assert_eq!(path, MessageRoute::Embedded);
    a.send_dm(&b.user_id(), b"ordinary send").await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(5), br.recv())
            .await
            .unwrap()
            .unwrap()
            .text,
        b"ordinary send"
    );
    // The first return stream must carry full TCP segments. A tiny reply
    // can pass even when only discovery and small packets get through.
    let reply = b"account reply".repeat(256);
    b.send_to_account(&a.account_id(), &reply, None)
        .await
        .unwrap();
    let received = timeout(Duration::from_secs(5), ar.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(received.text == reply);
    assert!(
        left.probe_path(&rid, &pb.user_id)
            .await
            .unwrap()
            .latency_ms
            .is_some()
    );
    // Model an accepted reply whose worker has consumed its last ready entry.
    // An unchanged pin cannot restart it. A genuinely restored route can.
    let pending = b
        .enqueue_to_account(&a.account_id(), b"on reconnect", None)
        .await
        .unwrap();
    let now = crate::node::node::now_millis();
    let event = {
        let mut store = b.delivery.lock().unwrap();
        let (id, reference, trigger) = store.next_ready_destination(None, now).unwrap();
        assert_eq!(pending, id);
        assert!(store.claim_destination(reference.event_id, trigger));
        reference.event_id
    };
    right.bind(&lid, &pa).await.unwrap();
    assert!(
        b.delivery
            .lock()
            .unwrap()
            .next_ready_destination(None, now)
            .is_none()
    );
    assert!(right.unbind(&lid));
    right.bind(&lid, &pa).await.unwrap();
    {
        let mut store = b.delivery.lock().unwrap();
        let (id, reference, _) = store.next_ready_destination(None, now).unwrap();
        assert_eq!((id, reference.event_id), (pending, event));
    }
    let worker = tokio::spawn(b.clone().run_delivery_loop());
    let received = timeout(Duration::from_secs(10), ar.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received.text, b"on reconnect");
    timeout(Duration::from_secs(10), async {
        while b.delivery_status(pending) != Some(crate::node::DeliveryStatus::Delivered) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(ar.try_recv().is_err());
    worker.abort();
    let _ = worker.await;
    for node in [&a, &b] {
        assert!(node.roster.lock().unwrap().peers().is_empty());
        assert_eq!(node.preferred_routes.lock().unwrap().len(), 0);
    }
    let revoked = a.privacy.overlay.lease(&pb.public()).unwrap();
    assert!(left.unbind(&rid));
    assert!(left.probe_path(&rid, &pb.user_id).await.is_err());
    assert!(!left.unbind(&rid));
    assert!(revoked.run(std::future::ready(())).await.is_none());
    assert!(a.send_dm(&b.user_id(), b"revoked").await.is_err());
    left.bind(&rid, &pb).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    a.roster.lock().unwrap().update(
        &b.signed_announce("b", addr.port()),
        addr.ip(),
        &a.user_id(),
    );
    let target = pb.public();
    let (client, server) = tokio::join!(a.sync_auto(&target, conv), async {
        let (stream, _) = timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        b.serve_overlay(stream, &pa.public()).await
    });
    assert_eq!(client.unwrap().0, MessageRoute::Direct);
    server.unwrap();
    drop(listener);
    assert_eq!(
        a.sync_auto(&pb.public(), conv).await.unwrap().0,
        MessageRoute::Embedded
    );
    a.send_dm(&b.user_id(), b"after LAN loss").await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(5), br.recv())
            .await
            .unwrap()
            .unwrap()
            .text,
        b"after LAN loss"
    );
    assert!(br.try_recv().is_err());
    let scope = left.refresh().await.unwrap().scope;
    let pin = crate::node::TailscalePin::new(&rid, &pb).unwrap();
    left.stop().await.unwrap();
    assert!(a.privacy.overlay.lease(&pb.public()).is_none());
    let mut child = mesh_talk_tailscale::Node::start(
        std::path::Path::new(&std::env::var_os("MESH_TSNET_HELPER").unwrap()),
        &dir.path().join("left"),
        "mesh-left",
        &std::env::var("MESH_TSNET_TEST_CONTROL").unwrap(),
    )
    .await
    .unwrap();
    timeout(Duration::from_secs(20), async {
        loop {
            let st = child.status().await.unwrap();
            if st.state == "Running" && st.peers.iter().any(|p| p.id == rid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    // The same remote node is online again, but its Mesh Talk listener
    // is still down. Exercise the actual helper error and worker admission
    // before enabling the listener. Never refresh the sender's binding.
    let account = a.account_id();
    let original = b
        .enqueue_to_account(&account, b"listener returning", None)
        .await
        .unwrap();
    let worker = tokio::spawn(b.clone().run_delivery_loop());
    timeout(Duration::from_secs(15), async {
        loop {
            if let Some(observed) = b.account_delivery_observations(&account, &[original])[0].2
                && observed.kind == crate::node::DeliveryObservationKind::EmbeddedRetryScheduled
            {
                assert!(observed.reason.is_none());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("an unavailable tsnet listener must schedule the pending message");
    assert!(ar.try_recv().is_err());
    let mut left = a.attach_tailscale(child).await.unwrap();
    left.restore("different", std::slice::from_ref(&pin))
        .await
        .unwrap();
    assert!(left.bindings().is_empty());
    let mut tampered = pin.clone();
    tampered.fingerprint.clear();
    left.restore(&scope, &[tampered]).await.unwrap();
    assert!(left.bindings().is_empty());
    left.restore(&scope, &[pin]).await.unwrap();
    assert_eq!(left.bindings(), vec![(rid.clone(), pb.public())]);
    timeout(Duration::from_secs(15), async {
        let recovered = ar.recv().await.unwrap();
        assert_eq!(recovered.message_id, Some(original));
        assert_eq!(recovered.text, b"listener returning");
        while b.delivery_status(original) != Some(crate::node::DeliveryStatus::Delivered) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("recover on the existing sender binding without external demand");
    worker.abort();
    let _ = worker.await;
    assert!(ar.try_recv().is_err());
    assert_eq!(
        a.sync_auto(&pb.public(), conv).await.unwrap().0,
        MessageRoute::Embedded
    );
    right.logout().await.unwrap();
    assert!(b.privacy.overlay.lease(&pa.public()).is_none());
    left.stop().await.unwrap();
    assert!(a.privacy.overlay.lease(&pb.public()).is_none());
}
