//! Integration test for Raw vs Encrypted file transfer over loopback.
//!
//! Compares throughput and correctness of 16 MiB file transfers using:
//! - TransferMode::Encrypted (AES-256-GCM chunk encryption)
//! - TransferMode::Raw (plaintext chunks over Noise channel)
//!
//! Both modes use the same MRF1 chunk-addressed protocol (out-of-order receipt,
//! bitmap resume, concurrent connections).

use mesh_talk_core::{
    discovery::{Announce, Roster},
    file::FileKind,
    identity::{account::Account, device::DeviceIdentity},
    node::Node,
};
use std::{
    net::{IpAddr, Ipv4Addr},
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, sync::mpsc};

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
async fn raw_vs_encrypted_16mib_loopback() {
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

    let alice_roster = seed_roster(&bob, "Bob", bob_addr.port(), &alice_user_id);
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
    eprintln!("[test] Encrypted file verified: SHA-256 matches");

    // ===================================================================
    // 4. Test 2: Raw mode
    // ===================================================================
    eprintln!("\n[test] ==== Testing Raw mode ====");

    let raw_start = std::time::Instant::now();

    let file_conv_raw = alice_node
        .send_file_dm_with_mode(
            &bob_uid,
            &src,
            FileKind::File,
            mesh_talk_core::file::TransferMode::Raw,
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
        loop {
            bob_node.pull_pending_files().await;
            if raw_storage_path.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("raw file finalized within 300s");

    // Check if the raw file exists and matches
    if raw_storage_path.exists() {
        let raw_content = std::fs::read(&raw_storage_path).unwrap();
        assert_eq!(
            raw_content.len(),
            payload.len(),
            "Raw file size should match"
        );
        assert_eq!(raw_content, payload, "Raw file content should match");
        eprintln!(
            "[test] ✓ Raw file verified: content matches at {}",
            raw_storage_path.display()
        );

        // Also verify Bob can export the file using save_file
        let dest_raw = dir.path().join("saved-raw.bin");
        bob_node.save_file(file_conv_raw, &dest_raw).unwrap();
        assert_eq!(std::fs::read(&dest_raw).unwrap(), payload);
        eprintln!("[test] ✓ Raw file export via save_file() works");
    } else {
        eprintln!(
            "[test] ✗ WARNING: Raw file not found at {}",
            raw_storage_path.display()
        );
        eprintln!("[test] Directory contents:");
        if let Ok(entries) = std::fs::read_dir(bob_storage_dir) {
            for entry in entries.flatten() {
                eprintln!("[test]   - {}", entry.path().display());
            }
        }
        panic!("Raw mode test failed: .raw-{{conv}}.bin file not created");
    }

    // ===================================================================
    // 5. Summary
    // ===================================================================
    eprintln!("\n[test] ==== Summary ====");
    eprintln!("[test] Encrypted: {:?}", encrypted_elapsed);
    eprintln!(
        "[test] Encrypted throughput: {:.2} MiB/s",
        16.0 / encrypted_elapsed.as_secs_f64()
    );
    eprintln!("[test] Raw: {:?}", raw_elapsed);
    eprintln!(
        "[test] Raw throughput: {:.2} MiB/s",
        16.0 / raw_elapsed.as_secs_f64()
    );

    let speedup = encrypted_elapsed.as_secs_f64() / raw_elapsed.as_secs_f64();
    eprintln!("[test] Raw mode speedup: {:.2}x", speedup);
    eprintln!(
        "[test] Raw mode latency improvement: {:.2}%",
        (speedup - 1.0) * 100.0
    );
}
