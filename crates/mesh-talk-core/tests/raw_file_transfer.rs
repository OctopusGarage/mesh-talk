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
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

/// Helper to create a roster with a single peer, seeded with its real listen port.
fn seed_roster(peer: &DeviceIdentity, name: &str, port: u16, exclude: &str) -> Arc<Mutex<Roster>> {
    let bp = Announce::new(peer, name, port);
    let roster = Arc::new(Mutex::new(Roster::default()));
    roster
        .lock()
        .unwrap()
        .update(&bp, IpAddr::V4(Ipv4Addr::LOCALHOST), exclude);
    roster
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
    let bob_addr = bob_listener.local_addr().unwrap();

    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_port = proxy.local_addr().unwrap().port();
    let observed_plaintext = Arc::new(AtomicUsize::new(0));
    let corrupt_at = 12 * 1024 * 1024 + 64 * 1024;
    let observation = Arc::clone(&observed_plaintext);
    let proxy_task = tokio::spawn(async move {
        while let Ok((sender, _)) = proxy.accept().await {
            let observation = Arc::clone(&observation);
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
                            // Corrupt a chunk after the first committed batch.
                            buffer[index] ^= 1;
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

    let alice_roster = seed_roster(&bob, "Bob", proxy_port, &alice_user_id);
    let bob_roster = seed_roster(&alice, "Alice", alice_addr.port(), &bob.public().user_id());

    let (a_dm, _a_dm_r) = mpsc::unbounded_channel();
    let (a_ch, _a_ch_r) = mpsc::unbounded_channel();
    let (a_f, _a_f_r) = mpsc::unbounded_channel();
    let (b_dm, _b_dm_r) = mpsc::unbounded_channel();
    let (b_ch, _b_ch_r) = mpsc::unbounded_channel();
    let (b_f, _b_f_r) = mpsc::unbounded_channel();

    let alice_node = Node::open_with_account(
        alice,
        Account::generate(),
        alice_roster,
        a_dm,
        a_ch,
        a_f,
        &dir.path().join("a/events.log"),
        &dir.path().join("a/sent.log"),
        "pw",
    )
    .unwrap();

    let bob_node = Node::open_with_account(
        bob,
        Account::generate(),
        bob_roster,
        b_dm,
        b_ch,
        b_f,
        &dir.path().join("b/events.log"),
        &dir.path().join("b/sent.log"),
        "pw",
    )
    .unwrap();

    bob_node.set_attachment_global_auto(true).unwrap();
    tokio::spawn(Arc::clone(&alice_node).run_accept_loop(alice_listener));
    tokio::spawn(Arc::clone(&bob_node).run_accept_loop(bob_listener));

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

    bob_node
        .test_sync_dm_manifest_by_user_id(&alice_user_id)
        .await
        .expect("bob synced alice DM manifest");

    let encrypted_elapsed = encrypted_start.elapsed();

    eprintln!(
        "[test] Encrypted transfer started in {:?}",
        encrypted_elapsed
    );

    // Bob actively pulls pending chunks, then saves once progress converges.
    let dest_encrypted = dir.path().join("saved-encrypted.bin");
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
    assert_eq!(observed_plaintext.load(Ordering::Acquire), 0);
    eprintln!("[test] Encrypted file verified: SHA-256 matches");

    // ===================================================================
    // 4. Test 2: Raw mode
    // ===================================================================
    eprintln!("\n[test] ==== Testing PlainTcp mode ====");

    let raw_start = std::time::Instant::now();

    let file_conv_raw = alice_node
        .send_file_dm_with_mode(
            &bob_uid,
            &src,
            FileKind::File,
            mesh_talk_core::file::TransferMode::PlainTcp,
        )
        .await
        .unwrap();

    eprintln!("[test] Raw file sent, file_conv={:?}", file_conv_raw);

    bob_node
        .test_sync_dm_manifest_by_user_id(&alice_user_id)
        .await
        .expect("bob synced alice Raw manifest");

    alice_node.test_flush_file_by_conv(file_conv_raw).await;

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

    tokio::time::timeout(std::time::Duration::from_secs(90), async {
        while !raw_storage_path.exists() {
            alice_node.test_flush_file_by_conv(file_conv_raw).await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("PlainTcp transfer recovered and published");

    let observed = observed_plaintext.load(Ordering::Acquire);
    assert!(
        observed > corrupt_at,
        "expected the plaintext payload on TCP"
    );
    assert!(
        observed < 25 * 1024 * 1024,
        "committed ranges must not be sent again"
    );
    assert!(bob_node.file_ready_to_save(file_conv_raw).unwrap());
    assert_eq!(std::fs::read(&raw_storage_path).unwrap(), payload);

    let dest_raw = dir.path().join("saved-raw.bin");
    bob_node.save_file(file_conv_raw, &dest_raw).unwrap();
    assert_eq!(std::fs::read(&dest_raw).unwrap(), payload);
    proxy_task.abort();
}
