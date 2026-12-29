//! Loopback coverage for encrypted and explicitly plaintext direct attachments.

use mesh_talk_core::{
    discovery::{Announce, Roster},
    file::FileKind,
    identity::{account::Account, device::DeviceIdentity},
    node::Node,
};
use std::{
    net::{IpAddr, Ipv4Addr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

/// Helper to create a roster with a single peer, seeded with its real listen port.
fn seed_roster(
    peer: &DeviceIdentity,
    account: &Account,
    name: &str,
    port: u16,
    exclude: &str,
) -> Arc<Mutex<Roster>> {
    let bp = Announce::new_with_account(peer, account, name, port);
    let roster = Arc::new(Mutex::new(Roster::default()));
    roster
        .lock()
        .unwrap()
        .update(&bp, IpAddr::V4(Ipv4Addr::LOCALHOST), exclude);
    roster
}

fn open_profile(
    device: DeviceIdentity,
    account: Account,
    roster: Arc<Mutex<Roster>>,
    profile: &std::path::Path,
) -> Arc<Node> {
    let (dm, _) = mpsc::unbounded_channel();
    let (channel, _) = mpsc::unbounded_channel();
    let (files, _) = mpsc::unbounded_channel();
    Node::open_with_account(
        device,
        account,
        roster,
        dm,
        channel,
        files,
        &profile.join("events.log"),
        &profile.join("sent.log"),
        "pw",
    )
    .unwrap()
}

async fn await_private_manifest(
    recipient: &Arc<Node>,
    source: &str,
    file: mesh_talk_core::eventlog::ConversationId,
) {
    let mut last_error = None;
    let ready = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            if recipient.file_progress(file).unwrap().is_some() {
                return;
            }
            if let Err(error) = recipient.test_sync_dm_manifest_by_user_id(source).await {
                last_error = Some(error);
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await;
    assert!(
        ready.is_ok(),
        "signed manifest was not installed, last exchange error {last_error:?}"
    );
}

#[tokio::test]
#[ignore = "native plaintext custody loopback — run separately"]
async fn plain_tcp_post_office_survives_sender_shutdown_and_relay_restart() {
    use mesh_talk_core::{
        postoffice::{IndexedPostOffice, federation::IndexedRelayEndpoint},
        storage::profile::ProfileStorageLease,
        transport::SecureChannel,
    };
    use std::time::Duration;
    use tokio::{
        sync::oneshot,
        task::{JoinHandle, JoinSet},
    };

    fn start_relay(
        port: TcpListener,
        identity: Arc<DeviceIdentity>,
        profile: &std::path::Path,
    ) -> (oneshot::Sender<()>, JoinHandle<()>) {
        let (ed, transport) = identity.secret_bytes();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(profile).unwrap(),
            &profile.join("events.log"),
            "pw",
            DeviceIdentity::from_secret_bytes(ed, transport),
        )
        .unwrap();
        let endpoint = Arc::new(IndexedRelayEndpoint::new(office.clone(), None, None));
        let (stop, mut stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            let (maintenance_stop, retirement) = tokio::sync::watch::channel(false);
            let maintenance = tokio::spawn(async move {
                office.run_maintenance(retirement).await.unwrap();
            });
            let mut sessions = JoinSet::new();
            loop {
                tokio::select! {
                    _ = &mut stopped => {
                        sessions.shutdown().await;
                        break;
                    }
                    admission = port.accept() => {
                        let (stream, _) = admission.unwrap();
                        let endpoint = Arc::clone(&endpoint);
                        let identity = identity.clone();
                        sessions.spawn(async move {
                            let channel = SecureChannel::accept(stream, &identity).await?;
                            endpoint.serve_tcp_connection_checked(channel, &identity).await
                        });
                    }
                    result = sessions.join_next(), if !sessions.is_empty() => {
                        result.unwrap().unwrap().ok();
                    }
                }
            }
            maintenance_stop.send(true).unwrap();
            maintenance.await.unwrap();
        });
        (stop, task)
    }

    let root = tempfile::tempdir().unwrap();
    let relay_profile = root.path().join("relay");
    std::fs::create_dir(&relay_profile).unwrap();
    let relay = Arc::new(DeviceIdentity::generate());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_addr = listener.local_addr().unwrap();
    let (stop, relay_task) = start_relay(listener, relay.clone(), &relay_profile);
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let blocked_port = closed.local_addr().unwrap().port();
    // Advertise an address where neither participant is accepting connections.
    drop(closed);
    let sender = DeviceIdentity::generate();
    let sender_keys = sender.secret_bytes();
    let sender_fingerprint = sender.public().user_id();
    let mut capacity = SecureChannel::connect(
        TcpStream::connect(relay_addr).await.unwrap(),
        &sender,
        Some(&relay.public()),
    )
    .await
    .unwrap();
    use mesh_talk_protocol::mailbox::capacity::{FileCapacity, file_capacity_request};
    capacity
        .send(&file_capacity_request(6 * 1024 * 1024))
        .await
        .unwrap();
    assert_eq!(
        FileCapacity::decode(&capacity.recv().await.unwrap()),
        Some(FileCapacity::Entire)
    );
    drop(capacity);
    let recipient = DeviceIdentity::generate();
    let sender_account = Account::generate();
    let sender_account_key = sender_account.secret_bytes();
    let recipient_account = Account::generate();
    let sender_roster = seed_roster(
        &recipient,
        &recipient_account,
        "Recipient",
        blocked_port,
        &sender.public().user_id(),
    );
    let recipient_roster = seed_roster(
        &sender,
        &sender_account,
        "Sender",
        blocked_port,
        &recipient.public().user_id(),
    );
    let announcement = Announce::new_post_office(&relay, "Office", relay_addr.port());
    for (roster, identity) in [(&sender_roster, &sender), (&recipient_roster, &recipient)] {
        roster
            .lock()
            .unwrap()
            .update(&announcement, relay_addr.ip(), &identity.public().user_id());
    }
    let sender_profile = root.path().join("sender");
    let recipient_profile = root.path().join("recipient");
    std::fs::create_dir(&sender_profile).unwrap();
    std::fs::create_dir(&recipient_profile).unwrap();
    let account_id = recipient_account.account_id();
    let sender = open_profile(
        sender,
        sender_account,
        sender_roster.clone(),
        &sender_profile,
    );
    sender.set_post_office_enabled(true);
    let payload = vec![0xA9; 6 * 1024 * 1024 + 231];
    let source = root.path().join("source.bin");
    std::fs::write(&source, &payload).unwrap();
    let (offer, file) = sender
        .enqueue_plain_file_to_account_progress_expiring_if(
            &account_id,
            &source,
            FileKind::File,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    sender.flush_delivery(offer).await;
    async fn wait_for_custody(
        sender: &Arc<Node>,
        relay_profile: &std::path::Path,
        file: mesh_talk_core::eventlog::ConversationId,
    ) -> std::path::PathBuf {
        let filename = format!(".raw-{}.bin", hex::encode(file.as_bytes()));
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                sender.test_flush_file_by_conv(file).await;
                let retained = std::fs::read_dir(relay_profile)
                    .unwrap()
                    .flatten()
                    .find(|entry| {
                        entry
                            .path()
                            .extension()
                            .is_some_and(|part| part == "plain-custody")
                    })
                    .into_iter()
                    .flat_map(|entry| {
                        std::fs::read_dir(entry.path())
                            .into_iter()
                            .flatten()
                            .flatten()
                    })
                    .map(|entry| entry.path().join(&filename))
                    .find(|path| path.is_file());
                if let Some(retained) = retained {
                    return retained;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("relay retained the exact plaintext attachment")
    }
    let keep = wait_for_custody(&sender, &relay_profile, file).await;
    assert_ne!(std::fs::read(&keep).unwrap(), payload);
    let (recalled, wrong_file) = sender
        .enqueue_plain_file_to_account_progress_expiring_if(
            &account_id,
            &source,
            FileKind::File,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    let remove = wait_for_custody(&sender, &relay_profile, wrong_file).await;
    stop.send(()).unwrap();
    relay_task.await.unwrap();
    sender.recall_account(&account_id, recalled).await.unwrap();
    assert!(
        remove.is_file(),
        "remotely stored bytes still exist while the post office is offline"
    );
    drop(sender);
    let listener = TcpListener::bind(relay_addr).await.unwrap();
    let (stop, relay_task) = start_relay(listener, relay, &relay_profile);
    let sender = open_profile(
        DeviceIdentity::from_secret_bytes(sender_keys.0, sender_keys.1),
        Account::from_secret_bytes(sender_account_key),
        sender_roster,
        &sender_profile,
    );
    sender.set_post_office_enabled(true);
    tokio::time::timeout(Duration::from_secs(15), async {
        while remove.exists() {
            sender.pull_pending_files().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("the reopened sender withdrew the original relay grants and the post office reclaimed the data");
    assert!(
        keep.is_file(),
        "withdrawal did not affect another attachment"
    );
    drop(sender);
    let recipient = open_profile(
        recipient,
        recipient_account,
        recipient_roster,
        &recipient_profile,
    );
    recipient.set_post_office_enabled(true);
    recipient.replace_verified_dm_pull_peers(vec![sender_fingerprint]);
    tokio::time::timeout(Duration::from_secs(30), async {
        while recipient.file_progress(file).unwrap().is_none() {
            recipient.drain_from_post_office().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the offer is available independently of its plaintext payload");
    assert_eq!(recipient.file_progress(file).unwrap().unwrap().done, 0);
    recipient.pull_pending_files().await;
    assert!(!recipient.file_ready_to_save(file).unwrap());
    recipient.decide_attachment(file, true).unwrap();
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            recipient.pull_pending_files().await;
            if recipient.file_ready_to_save(file).unwrap() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("offline recipient recovered the offer and payload from the restarted relay");
    let exported = root.path().join("export.bin");
    recipient.save_file(file, &exported).unwrap();
    assert_eq!(std::fs::read(&exported).unwrap(), payload);

    // The sender is offline. Recover from retained custody after the recipient
    // loses both its exported file and managed copy, preserving prior approval.
    recipient
        .record_download_receipt("recipient", file, &exported)
        .unwrap();
    std::fs::remove_file(&exported).unwrap();
    let cache = recipient_profile.join(format!(".raw-{}.bin", hex::encode(file.as_bytes())));
    if cache.exists() {
        std::fs::remove_file(cache).unwrap();
    }
    assert!(keep.is_file());
    assert!(!recipient.file_ready_to_save(file).unwrap());
    let consent = recipient.attachment_consent_status(file).unwrap();
    assert!(
        recipient
            .recover_missing_export("recipient", file, exported.to_str().unwrap())
            .unwrap()
    );
    tokio::time::timeout(Duration::from_secs(30), async {
        while !recipient.file_ready_to_save(file).unwrap() {
            recipient.pull_pending_files().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("second authenticated pull from retained custody");
    assert_eq!(recipient.attachment_consent_status(file).unwrap(), consent);
    assert!(!exported.exists());
    recipient.save_file(file, &exported).unwrap();
    assert_eq!(std::fs::read(exported).unwrap(), payload);
    stop.send(()).unwrap();
    relay_task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn call_pressure_paces_file_push_and_preserves_loopback_bytes() {
    use std::time::{Duration, Instant};
    let root = tempfile::tempdir().unwrap();
    let alice = DeviceIdentity::generate();
    let bob = DeviceIdentity::generate();
    let alice_account = Account::generate();
    let bob_account = Account::generate();
    let left = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let right = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let alice_roster = seed_roster(
        &bob,
        &bob_account,
        "Bob",
        right.local_addr().unwrap().port(),
        &alice.public().user_id(),
    );
    let bob_roster = seed_roster(
        &alice,
        &alice_account,
        "Alice",
        left.local_addr().unwrap().port(),
        &bob.public().user_id(),
    );
    let sender = open_profile(
        alice,
        alice_account,
        alice_roster,
        &root.path().join("sender"),
    );
    let recipient = open_profile(bob, bob_account, bob_roster, &root.path().join("recipient"));
    recipient.set_attachment_global_auto(true).unwrap();
    let mut workers = tokio::task::JoinSet::new();
    workers.spawn(sender.clone().run_accept_loop(left));
    workers.spawn(recipient.clone().run_accept_loop(right));
    for (index, plain) in [false, true].into_iter().enumerate() {
        let source = root.path().join(format!("source-{index}"));
        let export = root.path().join(format!("export-{index}"));
        let bytes: Vec<_> = (0..3 * mesh_talk_core::file::CHUNK_SIZE + 123)
            .map(|n| ((n + index) % 251) as u8)
            .collect();
        std::fs::write(&source, &bytes).unwrap();
        sender.set_call_upload_limit(Some(128));
        let start = Instant::now();
        let file = if plain {
            sender
                .enqueue_plain_file_to_account_progress_expiring_if(
                    &recipient.account_id(),
                    &source,
                    FileKind::File,
                    |_| {},
                    None,
                    |accept| accept(),
                )
                .await
                .unwrap()
                .1
        } else {
            sender
                .send_file_dm(&recipient.user_id(), &source, FileKind::File)
                .await
                .unwrap()
        };
        await_private_manifest(&recipient, &sender.user_id(), file).await;
        tokio::time::timeout(Duration::from_secs(30), async {
            while !recipient.file_ready_to_save(file).unwrap() {
                recipient.pull_pending_files().await;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        sender.report_call_pressure(false);
        // Four chunks require at least three 375 ms dispatch intervals.
        assert!(
            start.elapsed() >= Duration::from_millis(1125),
            "unpaced upload, plain={plain}"
        );
        recipient.save_file(file, &export).unwrap();
        assert_eq!(std::fs::read(export).unwrap(), bytes);
    }
    workers.shutdown().await;
}

#[tokio::test]
#[ignore = "raw file transfer loopback — run separately"]
async fn plain_tcp_and_encrypted_16mib_loopback() {
    // ===================================================================
    // 1. Setup: Two nodes (Alice sends, Bob receives)
    // ===================================================================
    let alice = DeviceIdentity::generate();
    let alice_user_id = alice.public().user_id();
    let bob = DeviceIdentity::generate();
    let dir = tempfile::tempdir().unwrap();

    let alice_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bob_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let alice_addr = alice_listener.local_addr().unwrap();
    let bob_port = Arc::new(AtomicU16::new(bob_listener.local_addr().unwrap().port()));

    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_port = proxy.local_addr().unwrap().port();
    let observed_plaintext = Arc::new(AtomicUsize::new(0));
    let corrupt_at = 12 * 1024 * 1024 + 64 * 1024;
    let observation = Arc::clone(&observed_plaintext);
    let paused = Arc::new(AtomicBool::new(false));
    let proxy_paused = Arc::clone(&paused);
    let proxy_target = Arc::clone(&bob_port);
    let proxy_task = tokio::spawn(async move {
        while let Ok((sender, _)) = proxy.accept().await {
            if proxy_paused.load(Ordering::Acquire) {
                continue;
            }
            let observation = Arc::clone(&observation);
            let paused = Arc::clone(&proxy_paused);
            let bob_addr = (Ipv4Addr::LOCALHOST, proxy_target.load(Ordering::Acquire));
            tokio::spawn(async move {
                let Ok(recipient) = TcpStream::connect(bob_addr).await else {
                    return;
                };
                let (mut sender_read, mut sender_write) = sender.into_split();
                let (mut recipient_read, mut recipient_write) = recipient.into_split();
                let forward = async {
                    let mut run = 0;
                    let mut buffer = [0; 8192];
                    loop {
                        let count = sender_read.read(&mut buffer).await?;
                        // An existing socket can be waiting inside read when
                        // another socket trips the fault. Close both directions.
                        if paused.load(Ordering::Acquire) {
                            return Err(std::io::ErrorKind::ConnectionAborted.into());
                        }
                        if count == 0 {
                            return recipient_write.shutdown().await;
                        }
                        let mut observed = 0;
                        let mut last_plaintext = None;
                        for (index, &byte) in buffer[..count].iter().enumerate() {
                            run = if byte == 0xAB { run + 1 } else { 0 };
                            if run > 1024 {
                                observed += 1;
                                last_plaintext = Some(index);
                            }
                        }
                        let previous = observation.fetch_add(observed, Ordering::AcqRel);
                        if previous < corrupt_at
                            && previous + observed >= corrupt_at
                            && let Some(index) = last_plaintext
                        {
                            // Corrupt a chunk after several committed batches.
                            buffer[index] ^= 1;
                            paused.store(true, Ordering::Release);
                            recipient_write.write_all(&buffer[..count]).await?;
                            return Err(std::io::ErrorKind::ConnectionAborted.into());
                        }
                        recipient_write.write_all(&buffer[..count]).await?;
                    }
                };
                let reverse = async {
                    tokio::io::copy(&mut recipient_read, &mut sender_write).await?;
                    sender_write.shutdown().await
                };
                let _ = tokio::try_join!(forward, reverse);
            });
        }
    });

    let alice_secret = alice.secret_bytes();
    let bob_secret = bob.secret_bytes();
    let alice_account = Account::generate().secret_bytes();
    let bob_account = Account::generate().secret_bytes();
    let open_pair = |alice_port| {
        let alice = DeviceIdentity::from_secret_bytes(alice_secret.0, alice_secret.1);
        let bob = DeviceIdentity::from_secret_bytes(bob_secret.0, bob_secret.1);
        let alice_account = Account::from_secret_bytes(alice_account);
        let bob_account = Account::from_secret_bytes(bob_account);
        let alice_roster = seed_roster(&bob, &bob_account, "Bob", proxy_port, &alice_user_id);
        let bob_roster = seed_roster(
            &alice,
            &alice_account,
            "Alice",
            alice_port,
            &bob.public().user_id(),
        );
        (
            open_profile(alice, alice_account, alice_roster, &dir.path().join("a")),
            open_profile(bob, bob_account, bob_roster, &dir.path().join("b")),
        )
    };
    let (alice_node, bob_node) = open_pair(alice_addr.port());
    bob_node.set_attachment_global_auto(true).unwrap();
    let alice_accept = tokio::spawn(Arc::clone(&alice_node).run_accept_loop(alice_listener));
    let bob_accept = tokio::spawn(Arc::clone(&bob_node).run_accept_loop(bob_listener));

    // ===================================================================
    // 2. Create a 16 MiB test file
    // ===================================================================
    let size = 16 * 1024 * 1024; // 16 MiB
    let payload = vec![0xABu8; size];
    let src = dir.path().join("test-16mib.bin");
    std::fs::write(&src, &payload).unwrap();

    eprintln!("[test] Created 16 MiB test file at {}", src.display());

    // ===================================================================
    // 3. Test 1: Encrypted mode (baseline)
    // ===================================================================
    eprintln!("\n[test] ==== Testing Encrypted mode ====");

    let encrypted_start = std::time::Instant::now();

    let bob_uid = bob_node.user_id();
    let file_conv_encrypted = alice_node
        .send_file_dm(&bob_uid, &src, FileKind::File)
        .await
        .unwrap();

    eprintln!(
        "[test] Encrypted file sent, file_conv={:?}",
        file_conv_encrypted
    );

    await_private_manifest(&bob_node, &alice_user_id, file_conv_encrypted).await;

    let encrypted_elapsed = encrypted_start.elapsed();

    eprintln!(
        "[test] Encrypted transfer started in {:?}",
        encrypted_elapsed
    );

    // Bob actively pulls pending chunks, then saves once progress converges.
    let dest_encrypted = dir.path().join("saved-encrypted.bin");
    let encrypted_neighbor = dir.path().join("saved-encrypted.bin.part");
    std::fs::write(&encrypted_neighbor, b"unrelated file").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(90), async {
        let mut pull_turn = 0usize;
        loop {
            bob_node.pull_pending_files().await;
            pull_turn += 1;
            if pull_turn % 100 == 1 {
                eprintln!(
                    "[test] Encrypted pull progress: {:?}",
                    bob_node.file_progress(file_conv_encrypted).unwrap()
                );
            }
            if bob_node
                .file_progress(file_conv_encrypted)
                .unwrap()
                .is_some_and(|p| p.done == p.total)
            {
                bob_node
                    .save_file(file_conv_encrypted, &dest_encrypted)
                    .unwrap();
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("bob pulled and saved encrypted file within 300s");

    assert_eq!(std::fs::read(&dest_encrypted).unwrap(), payload);
    assert_eq!(
        std::fs::read(&encrypted_neighbor).unwrap(),
        b"unrelated file"
    );
    assert_eq!(observed_plaintext.load(Ordering::Acquire), 0);
    eprintln!("[test] Encrypted file verified: SHA-256 matches");

    // ===================================================================
    // 4. Test 2: Raw mode
    // ===================================================================
    eprintln!("\n[test] ==== Testing PlainTcp mode ====");

    let raw_start = std::time::Instant::now();
    paused.store(true, Ordering::Release);

    let (_, file_conv_raw) = alice_node
        .enqueue_plain_file_to_account_progress_expiring_if(
            &bob_node.account_id(),
            &src,
            FileKind::File,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();

    eprintln!("[test] Raw file sent, file_conv={:?}", file_conv_raw);

    await_private_manifest(&bob_node, &alice_user_id, file_conv_raw).await;

    let raw_elapsed = raw_start.elapsed();

    eprintln!("[test] Raw transfer started in {:?}", raw_elapsed);

    // Bob verifies the Raw file
    // Raw mode files are saved as raw-{conv_hex}.bin in the storage directory
    // The storage directory is derived from the events.log path
    let bob_events_log = dir.path().join("b/events.log");
    let bob_storage_dir = bob_events_log.parent().expect("events log has parent");

    let raw_filename = format!(".raw-{}.bin", hex::encode(file_conv_raw.as_bytes()));
    let raw_storage_path = bob_storage_dir.join(&raw_filename);

    eprintln!(
        "[test] Looking for Raw file at: {}",
        raw_storage_path.display()
    );

    // Refuse the receiver's local part preparation before any plaintext is sent.
    // Then remove the failure and reuse the same durable outgoing intent.
    let part = bob_storage_dir.join(format!(
        ".raw-recv-{}.part",
        hex::encode(file_conv_raw.as_bytes())
    ));
    std::fs::create_dir(&part).unwrap();
    paused.store(false, Ordering::Release);
    alice_node.test_flush_file_by_conv(file_conv_raw).await;
    assert_eq!(observed_plaintext.load(Ordering::Acquire), 0);
    std::fs::remove_dir(&part).unwrap();
    // A call is sharing the sender before the proxy interrupts the upload.
    alice_node.set_call_upload_limit(Some(512));

    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while !paused.load(Ordering::Acquire) {
            alice_node.test_flush_file_by_conv(file_conv_raw).await;
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("proxy interrupted the transfer after the first batch");
    let checkpoint = bob_node.file_progress(file_conv_raw).unwrap().unwrap();
    assert!(checkpoint.done >= 64, "expected several committed ranges");
    assert!(
        checkpoint.done as usize * mesh_talk_core::file::CHUNK_SIZE < corrupt_at,
        "the corrupt range may not be acknowledged"
    );
    assert!(checkpoint.done < checkpoint.total);
    assert!(!raw_storage_path.exists());

    // The retained file version must survive both profiles closing and must not
    // be reconstructed from a changed original file when the sender comes back.
    std::fs::write(&src, b"replacement contents").unwrap();
    alice_accept.abort();
    bob_accept.abort();
    let _ = tokio::join!(alice_accept, bob_accept);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while Arc::strong_count(&alice_node) != 1 || Arc::strong_count(&bob_node) != 1 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("accept and send owners retired before reopening profiles");
    alice_node.close_profile().unwrap();
    bob_node.close_profile().unwrap();
    // A verified checkpoint can outlive local media corruption. Keep the
    // transfer resumable and prove that only the damaged cached chunk is retried.
    {
        use std::io::Write;
        let mut cached = std::fs::OpenOptions::new().write(true).open(&part).unwrap();
        use std::io::{Read, Seek};
        let mut byte = [0];
        std::fs::File::open(&part)
            .unwrap()
            .read_exact(&mut byte)
            .unwrap();
        cached.rewind().unwrap();
        cached.write_all(&[byte[0] ^ 1]).unwrap();
        cached.sync_data().unwrap();
    }
    let before_resume = observed_plaintext.load(Ordering::Acquire);

    let alice_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bob_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    bob_port.store(bob_listener.local_addr().unwrap().port(), Ordering::Release);
    let (alice_node, bob_node) = open_pair(alice_listener.local_addr().unwrap().port());
    assert_eq!(
        bob_node.file_progress(file_conv_raw).unwrap().unwrap().done,
        checkpoint.done
    );
    let alice_accept = tokio::spawn(Arc::clone(&alice_node).run_accept_loop(alice_listener));
    let bob_accept = tokio::spawn(Arc::clone(&bob_node).run_accept_loop(bob_listener));
    // Re-establish pressure on the new runtime. The old lease is ephemeral,
    // while the verified prefix survives restart. Hang up during recovery.
    alice_node.set_call_upload_limit(Some(128));
    paused.store(false, Ordering::Release);

    let resume = async {
        while !raw_storage_path.exists() {
            alice_node.test_flush_file_by_conv(file_conv_raw).await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    let hangup = async {
        while observed_plaintext.load(Ordering::Acquire) <= before_resume {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        alice_node.set_call_upload_limit(None);
    };
    tokio::time::timeout(std::time::Duration::from_secs(90), async {
        tokio::join!(resume, hangup);
    })
    .await
    .expect("PlainTcp transfer recovered and published after hangup");

    let observed = observed_plaintext.load(Ordering::Acquire);
    assert!(
        observed > corrupt_at,
        "expected the plaintext payload on TCP"
    );
    assert!(
        observed - before_resume
            <= std::fs::metadata(&raw_storage_path).unwrap().len() as usize
                - (checkpoint.done as usize - 1) * mesh_talk_core::file::CHUNK_SIZE,
        "the receiver may retry the damaged cached chunk but keeps all other committed ranges"
    );
    assert!(bob_node.file_ready_to_save(file_conv_raw).unwrap());
    assert_ne!(std::fs::read(&raw_storage_path).unwrap(), payload);

    let dest_raw = dir.path().join("saved-raw.bin");
    let plain_neighbor = dir.path().join("saved-raw.bin.part");
    std::fs::write(&plain_neighbor, b"unrelated file").unwrap();
    bob_node.save_file(file_conv_raw, &dest_raw).unwrap();
    assert_eq!(std::fs::read(&dest_raw).unwrap(), payload);
    assert_eq!(std::fs::read(&plain_neighbor).unwrap(), b"unrelated file");

    // Bob reaches Alice, but Alice cannot open a push connection to Bob.
    // Once Bob has the signed offer, its regular download worker can fetch it.
    paused.store(true, Ordering::Release);
    let pull_source = dir.path().join("receiver-initiated.bin");
    let pull_bytes = vec![0xAB; 320 * 1024];
    std::fs::write(&pull_source, &pull_bytes).unwrap();
    let (_, pull_file) = alice_node
        .enqueue_plain_file_to_account_progress_expiring_if(
            &bob_node.account_id(),
            &pull_source,
            FileKind::File,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    await_private_manifest(&bob_node, &alice_user_id, pull_file).await;
    let proxy_before_pull = observed_plaintext.load(Ordering::Acquire);
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while !bob_node.file_ready_to_save(pull_file).unwrap() {
            bob_node.pull_pending_files().await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("recipient finished its authenticated pull without a push connection");
    assert_eq!(
        observed_plaintext.load(Ordering::Acquire),
        proxy_before_pull
    );
    let pull_export = dir.path().join("saved-receiver-initiated.bin");
    bob_node.save_file(pull_file, &pull_export).unwrap();
    assert_eq!(std::fs::read(&pull_export).unwrap(), pull_bytes);

    // A completed private PlainTcp destination releases the sender's staged
    // copy. A retry must not read the user's original or fake local completion.
    bob_node
        .record_download_receipt("bob", pull_file, &pull_export)
        .unwrap();
    std::fs::remove_file(&pull_export).unwrap();
    let cache = bob_storage_dir.join(format!(".raw-{}.bin", hex::encode(pull_file.as_bytes())));
    if cache.exists() {
        std::fs::remove_file(cache).unwrap();
    }
    assert!(
        bob_node
            .recover_missing_export("bob", pull_file, pull_export.to_str().unwrap())
            .unwrap()
    );
    bob_node.pull_pending_files().await;
    assert!(!bob_node.file_ready_to_save(pull_file).unwrap());
    assert!(!pull_export.exists());
    alice_accept.abort();
    bob_accept.abort();
    proxy_task.abort();
}

#[tokio::test]
#[ignore = "large native file transfer loopback — run separately"]
async fn plain_tcp_larger_integrity_chunks_use_bounded_native_turns() {
    let dir = tempfile::tempdir().unwrap();
    let alice = DeviceIdentity::generate();
    let bob = DeviceIdentity::generate();
    let alice_account = Account::generate();
    let bob_account = Account::generate();
    let alice_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bob_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let alice_uid = alice.public().user_id();
    let alice_roster = seed_roster(
        &bob,
        &bob_account,
        "Bob",
        bob_listener.local_addr().unwrap().port(),
        &alice_uid,
    );
    let bob_roster = seed_roster(
        &alice,
        &alice_account,
        "Alice",
        alice_listener.local_addr().unwrap().port(),
        &bob.public().user_id(),
    );
    let alice_node = open_profile(
        alice,
        alice_account,
        alice_roster,
        &dir.path().join("alice"),
    );
    let bob_node = open_profile(bob, bob_account, bob_roster, &dir.path().join("bob"));
    bob_node.set_attachment_global_auto(true).unwrap();
    let alice_accept = tokio::spawn(Arc::clone(&alice_node).run_accept_loop(alice_listener));
    let bob_accept = tokio::spawn(Arc::clone(&bob_node).run_accept_loop(bob_listener));

    let size = 385 * 1024 * 1024 + 123;
    let source = dir.path().join("large.bin");
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut file = std::fs::File::create(&source).unwrap();
        file.set_len(size).unwrap();
        file.write_all(b"begin").unwrap();
        file.seek(SeekFrom::End(-3)).unwrap();
        file.write_all(b"end").unwrap();
    }
    let (_, file) = alice_node
        .enqueue_plain_file_to_account_progress_expiring_if(
            &bob_node.account_id(),
            &source,
            FileKind::File,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    await_private_manifest(&bob_node, &alice_uid, file).await;
    let chunks = bob_node.file_progress(file).unwrap().unwrap().total;
    assert!(u64::from(chunks) >= size.div_ceil(64 * 1024));
    let started = std::time::Instant::now();
    tokio::time::timeout(std::time::Duration::from_secs(180), async {
        while !bob_node.file_ready_to_save(file).unwrap() {
            bob_node.pull_pending_files().await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("larger logical chunks assemble from native-sized writes");
    eprintln!(
        "PlainTcp loopback published {size} bytes in {:?}",
        started.elapsed()
    );
    let export = dir.path().join("export.bin");
    bob_node.save_file(file, &export).unwrap();
    let retained = dir
        .path()
        .join("bob")
        .join(format!(".raw-{}.bin", hex::encode(file.as_bytes())));
    let wire_size = std::fs::metadata(retained).unwrap().len();
    assert_eq!(u64::from(chunks), wire_size.div_ceil(64 * 1024));
    assert_eq!(std::fs::metadata(&export).unwrap().len(), size);
    let checksum = |path: &std::path::Path| {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        std::io::copy(&mut std::fs::File::open(path).unwrap(), &mut digest).unwrap();
        digest.finalize()
    };
    assert_eq!(checksum(&export), checksum(&source));
    alice_accept.abort();
    bob_accept.abort();
}
