use super::*;
use crate::{
    discovery::{Announce, visibility::DiscoveryVisibility},
    identity::{account::Account, device::DeviceIdentity},
    node::test_support::node_with_files,
};
use tokio::{net::TcpListener, sync::Notify};

fn allow() -> Authority {
    Arc::new(|commit| commit())
}
async fn wait(node: &Node, wake: &Notify, phase: &str) -> Transfer {
    timeout(Duration::from_secs(12), async {
        loop {
            let next = wake.notified();
            let views = node.direct_file_transfers();
            if let Some(t) = views.iter().find(|t| t.phase == phase) {
                return t.clone();
            }
            assert!(
                !views.iter().any(|t| t.phase == "failed"),
                "unexpected failure awaiting {phase}"
            );
            next.await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("waiting for {phase}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_device_offer_requires_consent_and_completes_both_modes() {
    let ad = tempfile::tempdir().unwrap();
    let bd = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let alice = DeviceIdentity::generate();
    let bob = DeviceIdentity::generate();
    let alice_account = Account::generate();
    let bob_account = Account::generate();
    let ap = Announce::new_with_account(&alice, &alice_account, "Alice", 1234);
    let bp = Announce::new_with_account(
        &bob,
        &bob_account,
        "Bob",
        listener.local_addr().unwrap().port(),
    );
    let (a, _, _) = node_with_files(ad.path(), alice, alice_account, &bp);
    let (b, _, mut normal) = node_with_files(bd.path(), bob, bob_account, &ap);
    let aw = Arc::new(Notify::new());
    let bw = Arc::new(Notify::new());
    for (n, dir, proof, wake) in [(&a, &ad, &ap, aw.clone()), (&b, &bd, &bp, bw.clone())] {
        n.configure_privacy(
            dir.path(),
            "pw",
            proof,
            Arc::new(DiscoveryVisibility::new(true)),
        )
        .unwrap();
        n.enable_direct_files(Arc::new(move || wake.notify_one()));
    }
    let addr = listener.local_addr().unwrap();
    let generation = *a.network_changes.borrow();
    assert!(a.direct_file_endpoint(&bp.public(), &b.account_id(), addr, generation));
    a.network_changes.send_modify(|revision| *revision += 1);
    assert!(!a.direct_file_endpoint(&bp.public(), &b.account_id(), addr, generation));
    assert!(
        a.privacy_dial_direct_file(addr, &bp.public(), &b.account_id(), generation)
            .await
            .is_err()
    );

    // A directory can advertise an online account without a direct route.
    let relay_only = Announce::new_with_account(
        &DeviceIdentity::generate(),
        &Account::generate(),
        "Relay only",
        addr.port(),
    );
    let relay_account = relay_only.account_id().unwrap();
    a.roster
        .lock()
        .unwrap()
        .update_relayed(&relay_only, addr, &a.user_id());
    assert!(a.roster.lock().unwrap().get(&relay_only.user_id).is_some());
    assert!(a.direct_file_devices(&relay_account).is_empty());
    assert!(
        a.start_direct_file(
            relay_account,
            relay_only.user_id.clone(),
            ad.path().join("missing"),
            Protection::Encrypted,
            false,
            allow()
        )
        .await
        .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
    );
    let task = tokio::spawn(b.clone().run_accept_loop(listener));
    let source = ad.path().join("example.bin");
    let destination = bd.path().join("result.bin");
    // Distinct offsets expose repeated ranges and a short final native write.
    let data: Vec<u8> = (0..1024 * 1024 + 29).map(|i| (i % 251) as u8).collect();
    std::fs::write(&source, &data).unwrap();
    assert_eq!(a.direct_file_devices(&b.account_id()).len(), 1);
    assert!(
        a.start_direct_file(
            a.account_id(),
            bp.user_id.clone(),
            source.clone(),
            Protection::Encrypted,
            false,
            allow()
        )
        .await
        .is_err()
    );
    for protection in [Protection::Encrypted, Protection::Plaintext] {
        for (mode, expected) in [
            (false, "declined"),
            (false, "saved"),
            (true, "saved"),
            (true, "failed"),
            (false, "cancelled"),
        ] {
            let id = a
                .start_direct_file(
                    b.account_id(),
                    bp.user_id.clone(),
                    source.clone(),
                    protection,
                    mode,
                    allow(),
                )
                .await
                .unwrap();
            let offer = wait(&b, &bw, "offer").await;
            assert_eq!(offer.protection, protection);
            assert_eq!(offer.checksum, mode);
            assert_eq!(offer.account, a.account_id());
            assert!(!destination.exists());
            match expected {
                "cancelled" => b.cancel_direct_file(offer.id).unwrap(),
                "declined" => b.answer_direct_file(offer.id, None).unwrap(),
                "failed" => {
                    std::fs::write(&destination, b"keep").unwrap();
                    b.answer_direct_file(offer.id, Some((destination.clone(), allow())))
                        .unwrap();
                }
                _ => b
                    .answer_direct_file(offer.id, Some((destination.clone(), allow())))
                    .unwrap(),
            }
            wait(&b, &bw, expected).await;
            wait(
                &a,
                &aw,
                match expected {
                    "saved" => "sent",
                    "declined" => "declined",
                    _ => "failed",
                },
            )
            .await;
            if expected == "saved" {
                assert_eq!(std::fs::read(&destination).unwrap(), data);
            } else if expected == "failed" {
                assert_eq!(std::fs::read(&destination).unwrap(), b"keep");
            } else {
                assert!(!destination.exists())
            }
            if destination.exists() {
                std::fs::remove_file(&destination).unwrap();
            }
            a.cancel_direct_file(id).unwrap();
            b.cancel_direct_file(offer.id).unwrap();
        }
    }
    // A live source can change while the destination picker is open. Even
    // without a digest the sender must withhold completion on a size change.
    for changed in [true, false] {
        if !changed {
            std::fs::write(&source, []).unwrap();
        }
        let id = a
            .start_direct_file(
                b.account_id(),
                bp.user_id.clone(),
                source.clone(),
                Protection::Encrypted,
                false,
                allow(),
            )
            .await
            .unwrap();
        let offer = wait(&b, &bw, "offer").await;
        if changed {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&source)
                .unwrap()
                .set_len(data.len() as u64 + 1)
                .unwrap();
        }
        b.answer_direct_file(offer.id, Some((destination.clone(), allow())))
            .unwrap();
        if changed {
            wait(&a, &aw, "failed").await;
            wait(&b, &bw, "failed").await;
            assert!(!destination.exists());
        } else {
            wait(&a, &aw, "sent").await;
            wait(&b, &bw, "saved").await;
            assert_eq!(std::fs::metadata(&destination).unwrap().len(), 0);
            std::fs::remove_file(&destination).unwrap();
        }
        a.cancel_direct_file(id).unwrap();
        b.cancel_direct_file(offer.id).unwrap();
    }
    // Drive the real wire protocol with a corrupt digest, and with authority
    // revoked while the sender is holding the final authenticated frame.
    for revoke in [false, true] {
        use std::sync::atomic::{AtomicBool, Ordering};
        let valid = Arc::new(AtomicBool::new(true));
        let flag = valid.clone();
        let guard: Authority = Arc::new(move |commit| {
            if !flag.load(Ordering::SeqCst) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            commit()
        });
        let mut wire = a
            .privacy_dial_interactive(addr, &bp.public())
            .await
            .unwrap();
        wire.send(&[PREFIX, &[1], &3u64.to_be_bytes(), b"abc.bin"].concat())
            .await
            .unwrap();
        let offer = wait(&b, &bw, "offer").await;
        b.answer_direct_file(offer.id, Some((destination.clone(), guard)))
            .unwrap();
        assert_eq!(wire.recv().await.unwrap(), ACCEPT);
        wire.direct_file_block(&mut [1, 2, 3], true).await.unwrap();
        let digest = ring::digest::digest(&ring::digest::SHA256, &[1, 2, 3]);
        if revoke {
            valid.store(false, Ordering::SeqCst);
        }
        let _ = wire
            .send(if revoke { digest.as_ref() } else { &[0; 32] })
            .await;
        wait(&b, &bw, "failed").await;
        assert!(!destination.exists());
        b.cancel_direct_file(offer.id).unwrap();
    }
    // A valid Noise frame with a wrong body length must never be published.
    let mut wire = a
        .privacy_dial_interactive(addr, &bp.public())
        .await
        .unwrap();
    wire.send(&[PREFIX, &[2], &3u64.to_be_bytes(), b"short.bin"].concat())
        .await
        .unwrap();
    let offer = wait(&b, &bw, "offer").await;
    b.answer_direct_file(offer.id, Some((destination.clone(), allow())))
        .unwrap();
    assert_eq!(wire.recv().await.unwrap(), ACCEPT_ENCRYPTED);
    wire.send(b"ab").await.unwrap();
    wait(&b, &bw, "failed").await;
    assert!(!destination.exists());
    assert!(normal.try_recv().is_err());
    task.abort();
    let _ = task.await;
    // Discovery can outlive the TCP listener. No automatic resend or custody.
    let id = a
        .start_direct_file(
            b.account_id(),
            bp.user_id.clone(),
            source,
            Protection::Encrypted,
            false,
            allow(),
        )
        .await
        .unwrap();
    let unavailable = wait(&a, &aw, "offline").await;
    assert_eq!(unavailable.id, id);
    assert_eq!(unavailable.done, 0);
    a.cancel_direct_file(id).unwrap();
    assert!(a.direct_file_transfers().is_empty());
}

#[test]
fn rejects_unsafe_offers() {
    for name in ["", "..", "a/b", "a\\b", "bad\nname", "a:b"] {
        assert!(validate(name, 1).is_err())
    }
    assert!(validate("x", crate::file::MAX_TRANSFER_BYTES + 1).is_err());
}

#[test]
fn encrypted_offers_cannot_be_accepted_as_legacy_plaintext() {
    for flags in 0..=255 {
        match Protection::parse(flags) {
            Some((mode, hash)) => {
                assert_eq!(mode.flags(hash), flags);
                assert_eq!(mode.acceptance() == ACCEPT, flags < 2);
                assert!(flags <= 3);
            }
            None => assert!(flags > 3),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_transfer_to_certified_sibling_only() {
    use crate::node::account_devices::AccountDevice;
    let ad = tempfile::tempdir().unwrap();
    let bd = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let alice = DeviceIdentity::generate();
    let bob = DeviceIdentity::generate();
    let account = Account::generate();
    let other = Account::from_secret_bytes(account.secret_bytes());
    let ap = Announce::new_with_account(&alice, &account, "Mac", 1234);
    let backend = listener.local_addr().unwrap();
    let proxy = Arc::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
    let bp = Announce::new_with_account(&bob, &other, "PC", proxy.local_addr().unwrap().port());
    let (a, _, _) = node_with_files(ad.path(), alice, account, &bp);
    let (b, _, _) = node_with_files(bd.path(), bob, other, &ap);
    let aw = Arc::new(Notify::new());
    let bw = Arc::new(Notify::new());
    for (n, dir, proof, peer, wake) in [
        (&a, &ad, &ap, &bp, aw.clone()),
        (&b, &bd, &bp, &ap, bw.clone()),
    ] {
        assert!(!n.direct_identity_allowed(&proof.public(), &n.account_id()));
        assert!(n.direct_file_devices(&n.account_id()).is_empty());
        n.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: peer.public(),
                certificate: n.account.certify(&peer.public().ed25519_pub),
            })
            .unwrap();
        n.configure_privacy(
            dir.path(),
            "pw",
            proof,
            Arc::new(DiscoveryVisibility::new(true)),
        )
        .unwrap();
        n.enable_direct_files(Arc::new(move || wake.notify_one()));
        assert_eq!(n.direct_file_devices(&n.account_id()).len(), 1);
    }
    let task = tokio::spawn(b.clone().run_accept_loop(listener));
    let path = ad.path().join("self.bin");
    std::fs::write(&path, b"personal").unwrap();
    for mode in [Protection::Encrypted, Protection::Plaintext] {
        // Observe the actual sender-to-receiver TCP bytes, including handshakes.
        let observer = proxy.clone();
        let capture = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (client, _) = observer.accept().await.unwrap();
            let server = TcpStream::connect(backend).await.unwrap();
            let (mut from_client, mut to_client) = client.into_split();
            let (mut from_server, mut to_server) = server.into_split();
            let mut bytes = Vec::new();
            let forward = async {
                let mut buf = [0; 4096];
                loop {
                    let n = from_client.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    to_server.write_all(&buf[..n]).await.unwrap();
                }
            };
            tokio::select! {
                _ = forward => {},
                _ = tokio::io::copy(&mut from_server, &mut to_client) => {},
            }
            bytes
        });
        let id = a
            .start_direct_file(
                a.account_id(),
                bp.user_id.clone(),
                path.clone(),
                mode,
                false,
                allow(),
            )
            .await
            .unwrap();
        let offer = wait(&b, &bw, "offer").await;
        assert_eq!(offer.protection, mode);
        let dest = bd.path().join(offer.id.to_string());
        b.answer_direct_file(offer.id, Some((dest.clone(), allow())))
            .unwrap();
        wait(&a, &aw, "sent").await;
        assert_eq!(std::fs::read(dest).unwrap(), b"personal");
        let bytes = timeout(IDLE, capture).await.unwrap().unwrap();
        assert_eq!(
            bytes.windows(8).any(|w| w == b"personal"),
            mode == Protection::Plaintext
        );
        a.cancel_direct_file(id).unwrap();
    }
    task.abort();
    let _ = task.await;
}

// Both local decisions in the last round must be queued before the sender
// can withdraw either invitation. The socket tasks still race after we yield.
#[tokio::test(flavor = "current_thread")]
async fn account_invitation_decline_does_not_veto_another_device() {
    let dir = tempfile::tempdir().unwrap();
    let alice = DeviceIdentity::generate();
    let account = Account::generate();
    let ap = Announce::new_with_account(&alice, &account, "Alice", 1234);
    let family = Account::generate();
    let mut receivers = Vec::new();
    for name in ["Laptop", "Desktop"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let identity = DeviceIdentity::generate();
        let proof = Announce::new_with_account(
            &identity,
            &family,
            name,
            listener.local_addr().unwrap().port(),
        );
        let path = dir.path().join(name);
        std::fs::create_dir(&path).unwrap();
        let (node, _, _) = node_with_files(
            &path,
            identity,
            Account::from_secret_bytes(family.secret_bytes()),
            &ap,
        );
        node.configure_privacy(
            &path,
            "pw",
            &proof,
            Arc::new(DiscoveryVisibility::new(true)),
        )
        .unwrap();
        let wake = Arc::new(Notify::new());
        let w = wake.clone();
        node.enable_direct_files(Arc::new(move || w.notify_one()));
        let task = tokio::spawn(node.clone().run_accept_loop(listener));
        receivers.push((node, proof, wake, task));
    }
    let (a, _, _) = node_with_files(dir.path(), alice, account, &receivers[0].1);
    a.roster
        .lock()
        .unwrap()
        .update(&receivers[1].1, "127.0.0.1".parse().unwrap(), &a.user_id());
    a.configure_privacy(
        dir.path(),
        "pw",
        &ap,
        Arc::new(DiscoveryVisibility::new(true)),
    )
    .unwrap();
    let wake = Arc::new(Notify::new());
    let w = wake.clone();
    a.enable_direct_files(Arc::new(move || w.notify_one()));
    let source = dir.path().join("source");
    let dest = dir.path().join("dest");
    std::fs::write(&source, b"only once").unwrap();
    a.start_direct_file(
        receivers[0].0.account_id(),
        "*".into(),
        source.clone(),
        Protection::Encrypted,
        false,
        allow(),
    )
    .await
    .unwrap();
    let [(b, _, bw, _), (c, _, cw, _)] = receivers.as_slice() else {
        unreachable!()
    };
    let first = wait(b, bw, "offer").await;
    let second = wait(c, cw, "offer").await;
    b.answer_direct_file(first.id, None).unwrap();
    wait(b, bw, "declined").await;
    c.answer_direct_file(second.id, Some((dest.clone(), allow())))
        .unwrap();
    assert_eq!(wait(&a, &wake, "sent").await.device, c.user_id());
    assert_eq!(std::fs::read(dest).unwrap(), b"only once");
    let next = dir.path().join("next");
    a.start_direct_file(
        b.account_id(),
        "*".into(),
        source.clone(),
        Protection::Encrypted,
        false,
        allow(),
    )
    .await
    .unwrap();
    let first = wait(b, bw, "offer").await;
    let second = wait(c, cw, "offer").await;
    b.answer_direct_file(first.id, Some((next.clone(), allow())))
        .unwrap();
    assert_eq!(wait(c, cw, "taken").await.id, second.id);
    // Once the other device has won, a late click must be rejected.
    let late = dir.path().join("late");
    assert_eq!(
        c.answer_direct_file(second.id, Some((late.clone(), allow())))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(wait(b, bw, "saved").await.id, first.id);
    assert_eq!(std::fs::read(&next).unwrap(), b"only once");
    assert!(!late.exists());
    timeout(Duration::from_secs(12), async {
        loop {
            let next = wake.notified();
            if a.direct_file_transfers()
                .iter()
                .filter(|t| t.phase == "sent")
                .count()
                == 2
            {
                break;
            }
            next.await;
        }
    })
    .await
    .unwrap();
    let id = a
        .start_direct_file(
            b.account_id(),
            "*".into(),
            source,
            Protection::Encrypted,
            false,
            allow(),
        )
        .await
        .unwrap();
    let first = wait(b, bw, "offer").await;
    let second = wait(c, cw, "offer").await;
    let left = dir.path().join("left");
    let right = dir.path().join("right");
    b.answer_direct_file(first.id, Some((left.clone(), allow())))
        .unwrap();
    c.answer_direct_file(second.id, Some((right.clone(), allow())))
        .unwrap();
    for (node, offer) in [(b, first.id), (c, second.id)] {
        assert!(
            node.direct_file_transfers()
                .iter()
                .any(|t| t.id == offer && t.phase == "connecting")
        );
    }
    let winner = timeout(Duration::from_secs(12), async {
        loop {
            let next = wake.notified();
            if let Some(sent) = a
                .direct_file_transfers()
                .into_iter()
                .find(|t| t.id == id && t.phase == "sent")
            {
                break sent.device;
            }
            next.await;
        }
    })
    .await
    .unwrap();
    assert_ne!(left.exists(), right.exists());
    let (device, saved) = if left.exists() { (b, left) } else { (c, right) };
    assert_eq!(winner, device.user_id());
    assert_eq!(std::fs::read(saved).unwrap(), b"only once");
    for (_, _, _, task) in receivers {
        task.abort();
        let _ = task.await;
    }
}
