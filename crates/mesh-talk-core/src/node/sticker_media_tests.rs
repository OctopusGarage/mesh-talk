use super::*;
use crate::file::FileKind;
use crate::identity::{account::Account, device::DeviceIdentity};
use base64::Engine;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub(super) fn open(dir: &Path, device: DeviceIdentity, account: Account) -> Arc<Node> {
    let (dm, _) = mpsc::unbounded_channel();
    let (ch, _) = mpsc::unbounded_channel();
    let (files, _) = mpsc::unbounded_channel();
    Node::open_with_account(
        device,
        account,
        Arc::new(Mutex::new(crate::discovery::Roster::default())),
        dm,
        ch,
        files,
        &dir.join("events.log"),
        &dir.join("sent.log"),
        "pw",
    )
    .unwrap()
}

fn sticker(dir: &Path, color: u8) -> (std::path::PathBuf, Vec<u8>) {
    let name = format!(
        "mt-sticker-v1-{}.png",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("pack:example:wave\n👋")
    );
    let bytes = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==").unwrap();
    let path = dir.join(name);
    let mut bytes = bytes;
    // Trailing bytes preserve a decodable PNG but change exact content identity.
    bytes.push(color);
    std::fs::write(&path, &bytes).unwrap();
    (path, bytes)
}

#[tokio::test]
async fn channel_sticker_recovery_keeps_local_bytes_and_verified_recipient_completion() {
    check_channel_sticker_recovery(false).await;
}

#[tokio::test]
async fn channel_sticker_recovery_after_deferred_receive() {
    check_channel_sticker_recovery(true).await;
}

async fn check_channel_sticker_recovery(defer_receive: bool) {
    use crate::discovery::Announce;
    use tokio::net::TcpListener;
    let ad = tempfile::tempdir().unwrap();
    let bd = tempfile::tempdir().unwrap();
    let alice = DeviceIdentity::generate();
    let alice_account = Account::generate();
    let bob = DeviceIdentity::generate();
    let bob_account = Account::generate();
    let alice_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bob_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ap = Announce::new_with_account(
        &alice,
        &alice_account,
        "Alice",
        alice_listener.local_addr().unwrap().port(),
    );
    let bp = Announce::new_with_account(
        &bob,
        &bob_account,
        "Bob",
        bob_listener.local_addr().unwrap().port(),
    );
    let (a, _, _) = super::test_support::node_with_files(ad.path(), alice, alice_account, &bp);
    let (b, _, mut received) =
        super::test_support::node_with_files(bd.path(), bob, bob_account, &ap);
    let alice_server = tokio::spawn(a.clone().run_accept_loop(alice_listener));
    let bob_server = tokio::spawn(b.clone().run_accept_loop(bob_listener));
    let channel = a
        .create_channel("sticker recovery", vec![b.identity.public()])
        .await
        .unwrap();
    // Creation returns on the sender before the receiver necessarily has
    // the signed membership needed to accept a channel media offer.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let members = b.channel_members(channel);
            if members.contains(&a.identity.public()) && members.contains(&b.identity.public()) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Bob must observe both channel members before the sticker send");
    let (path, bytes) = sticker(ad.path(), 0);
    if defer_receive {
        b.storage
            .database()
            .transaction(|c| {
                c.execute_batch(
                    "CREATE TRIGGER defer_sticker BEFORE INSERT ON reception_pending
                             BEGIN SELECT RAISE(ABORT, 'defer sticker reception'); END;",
                )?;
                Ok(())
            })
            .unwrap();
    }
    let file = a
        .send_file_channel(channel, &path, FileKind::Media)
        .await
        .unwrap();
    let bob_server = if defer_receive {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while b.pending_channel_file() != Some(channel) {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("failed reception retains the channel for a later turn");
        // Stop inbound sessions and group gossip so a second network turn
        // cannot mask a missing local file-receive continuation.
        bob_server.abort();
        assert!(bob_server.await.unwrap_err().is_cancelled());
        assert!(matches!(
            received.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        b.storage
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER defer_sticker;")?;
                Ok(())
            })
            .unwrap();
        None
    } else {
        Some(bob_server)
    };
    // The participant runs file reception separately from run_accept_loop.
    // Scope it to offer observation so subsequent pulls stay under test control.
    let offer = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::select! {
            biased;
            offer = received.recv() => offer,
            _ = Box::pin(b.clone().run_file_receive_recovery()) => panic!("file receiver stopped"),
        }
    })
    .await
    .expect("channel sticker offer arrives over authenticated TCP")
    .unwrap();
    assert_eq!(offer.file_conv, file);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !b.has_media(file) {
            b.pull_pending_files().await;
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("channel sticker bytes become durable");
    assert_eq!(b.read_media(file).as_deref(), Some(bytes.as_slice()));
    // Current group delivery reserves real recipient completion without a DM
    // receipt. Only the source's own preview lacks an incoming completion row.
    let final_chunk = a
        .log
        .lock()
        .unwrap()
        .events(&file)
        .unwrap()
        .last()
        .unwrap()
        .id;
    assert!(b.has_verified_file_completion(file));
    assert!(
        b.historical_file_completion(file, final_chunk, &a.identity.public())
            .unwrap()
    );
    assert!(!a.has_verified_file_completion(file));
    assert!(a.delivery.lock().unwrap().cards_for_file(file).is_empty());
    let stored = b.media.path_for(file, &offer.name);
    let ciphertext = std::fs::read(&stored).unwrap();
    let source_stored = a.media.path_for(file, &offer.name);
    let source_ciphertext = std::fs::read(&source_stored).unwrap();
    for _ in 0..3 {
        // An incoming file fingerprint reaches this callback before chunk-page
        // requests. The source must retain its signed chunks for group members.
        a.process_file_events(file);
        assert_eq!(
            std::fs::read(&source_stored).unwrap(),
            source_ciphertext,
            "an own preview must not be decoded and encrypted again on each recovery callback"
        );
        assert!(a.log.lock().unwrap().has(&final_chunk).unwrap());
        b.files.lock().unwrap().request_download(file).unwrap();
        b.pull_pending_files().await;
        assert_eq!(
            std::fs::read(&stored).unwrap(),
            ciphertext,
            "completed group media must not be decoded and encrypted again on each recovery wake"
        );
        assert!(
            !b.files.lock().unwrap().pending_for_test(file),
            "verified group media completion retires local recovery"
        );
    }
    assert!(!a.has_verified_file_completion(file));
    assert!(a.delivery.lock().unwrap().retry_receipts(1).is_empty());
    assert!(
        b.historical_file_completion(file, final_chunk, &a.identity.public())
            .unwrap()
    );
    assert!(b.delivery.lock().unwrap().retry_receipts(1).is_empty());
    std::fs::remove_file(&stored).unwrap();
    b.files.lock().unwrap().request_download(file).unwrap();
    b.pull_pending_files().await;
    assert_eq!(
        b.read_media(file).as_deref(),
        Some(bytes.as_slice()),
        "a missing local copy must still be recovered"
    );
    assert!(!b.files.lock().unwrap().pending_for_test(file));
    assert!(
        b.historical_file_completion(file, final_chunk, &a.identity.public())
            .unwrap()
    );
    a.runtime_work.close();
    b.runtime_work.close();
    alice_server.abort();
    if let Some(server) = bob_server {
        server.abort();
        let _ = server.await;
    }
    let _ = alice_server.await;
    for node in [&a, &b] {
        tokio::time::timeout(std::time::Duration::from_secs(5), node.runtime_work.drain())
            .await
            .expect("sticker recovery fixture must drain admitted work");
    }
}

#[tokio::test]
async fn repeated_sticker_reuses_bytes_and_history_survives_source_removal_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let device = DeviceIdentity::generate();
    let secret = device.secret_bytes();
    let account = Account::generate();
    let account_secret = account.secret_bytes();
    let target = account.account_id();
    let node = open(dir.path(), device, account);
    let (path, bytes) = sticker(dir.path(), 0);
    let (first, file) = node
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    let (second, repeated) = node
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(
        file, repeated,
        "repeated stickers reuse the verified file conversation"
    );
    assert_eq!(node.account_history(&target, 10).unwrap().len(), 2);
    assert!(
        node.reusable_sticker(
            crate::eventlog::ConversationId::new([9; 32]),
            None,
            path.file_name().unwrap().to_str().unwrap(),
            &bytes,
            None
        )
        .unwrap()
        .is_none(),
        "a different host cannot reuse this file key"
    );
    assert_eq!(node.read_media(file).unwrap(), bytes);
    std::fs::remove_file(&path).unwrap();
    node.delete_message(
        super::conversation::account_conversation_id(&node.account.account_id(), &target),
        first,
        true,
    )
    .unwrap();
    assert_eq!(
        node.read_media(file).unwrap(),
        bytes,
        "deleting one reference retains the other"
    );
    drop(node);
    let reopened = open(
        dir.path(),
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
        Account::from_secret_bytes(account_secret),
    );
    assert_eq!(reopened.read_media(file).unwrap(), bytes);
    assert_eq!(reopened.account_history(&target, 10).unwrap().len(), 1);
}

#[tokio::test]
async fn repeated_sticker_restages_after_transient_chunk_reclamation() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let target = account.account_id();
    let node = open(dir.path(), DeviceIdentity::generate(), account);
    let (path, bytes) = sticker(dir.path(), 0);
    let (first, file) = node
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    // Completion can reclaim this transient DAG while durable preview survives.
    node.log.lock().unwrap().drop_conversation(&file).unwrap();
    assert!(node.read_file_internal(file).is_err());
    assert_eq!(node.read_media(file).as_deref(), Some(bytes.as_slice()));
    let (second, restaged) = node
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    assert_ne!(first, second);
    assert_ne!(
        file, restaged,
        "reclaimed signed chunks require fresh staging"
    );
    assert_eq!(node.read_file_internal(restaged).unwrap(), bytes);
    assert_eq!(node.read_media(file).unwrap(), bytes);
    let rows = node.account_history(&target, 10).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().filter(|row| row.id == first).count(), 1);
    assert_eq!(rows.iter().filter(|row| row.id == second).count(), 1);
}

#[tokio::test]
async fn sticker_cache_does_not_alias_replaced_images_or_different_deadlines() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let target = account.account_id();
    let node = open(dir.path(), DeviceIdentity::generate(), account);
    let (path, first_bytes) = sticker(dir.path(), 1);
    let (_, first) = node
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    let (_, second_bytes) = sticker(dir.path(), 2);
    let (_, second) = node
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(node.read_media(first).unwrap(), first_bytes);
    assert_eq!(node.read_media(second).unwrap(), second_bytes);
    let deadline = super::node::now_millis() + 60_000;
    let (_, expiring) = node
        .enqueue_file_to_account_progress_expiring_if(
            &target,
            &path,
            FileKind::Media,
            |_| {},
            Some(deadline),
            |accept| accept(),
        )
        .await
        .unwrap();
    assert_ne!(second, expiring, "retention scopes never share a file key");
}

#[tokio::test]
async fn malformed_sticker_image_is_rejected_before_staging() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let target = account.account_id();
    let node = open(dir.path(), DeviceIdentity::generate(), account);
    let (path, _) = sticker(dir.path(), 0);
    std::fs::write(&path, b"not an image").unwrap();
    assert!(
        node.enqueue_file_to_account(&target, &path, FileKind::Media)
            .await
            .is_err()
    );
    assert!(node.account_history(&target, 10).unwrap().is_empty());
}

#[tokio::test]
async fn sticker_recall_account_keeps_other_reference_and_excludes_recalled_cache_sources() {
    let dir = tempfile::tempdir().unwrap();
    let node = open(dir.path(), DeviceIdentity::generate(), Account::generate());
    let target = node.account_id();
    let (path, bytes) = sticker(dir.path(), 0);
    let (first, shared) = node
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    let (second, repeated) = node
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    assert_eq!(shared, repeated);
    node.recall_account(&target, first).await.unwrap();
    let history = node.account_history(&target, 10).unwrap();
    assert!(history.iter().find(|row| row.id == first).unwrap().recalled);
    assert!(
        history
            .iter()
            .find(|row| row.id == second)
            .unwrap()
            .file
            .is_some()
    );
    assert_eq!(node.read_media(shared).unwrap(), bytes);
    node.recall_account(&target, second).await.unwrap();
    let (_, fresh) = node
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    assert_ne!(
        shared, fresh,
        "recalled account messages are not cache sources"
    );
}

#[tokio::test]
async fn sticker_recall_channel_preserves_other_message_references() {
    let dir = tempfile::tempdir().unwrap();
    let node = open(dir.path(), DeviceIdentity::generate(), Account::generate());
    let channel = node.create_channel("recall", vec![]).await.unwrap();
    let (path, bytes) = sticker(dir.path(), 0);
    let (first, file) = node
        .enqueue_file_channel_progress_expiring_if(
            channel,
            &path,
            FileKind::Media,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    let (second, shared) = node
        .enqueue_file_channel_progress_expiring_if(
            channel,
            &path,
            FileKind::Media,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    assert_eq!(file, shared);
    node.recall_channel(channel, first).await.unwrap();
    let history = node.channel_history(channel, 10).unwrap();
    assert!(history.iter().find(|row| row.id == first).unwrap().recalled);
    assert!(
        history
            .iter()
            .find(|row| row.id == second)
            .unwrap()
            .file
            .is_some()
    );
    assert_eq!(node.read_media(shared).unwrap(), bytes);
}

#[tokio::test]
async fn channel_sticker_reuses_only_its_own_group_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let node = open(dir.path(), DeviceIdentity::generate(), Account::generate());
    let first_group = node.create_channel("first", vec![]).await.unwrap();
    let second_group = node.create_channel("second", vec![]).await.unwrap();
    let (path, bytes) = sticker(dir.path(), 0);
    let (_, first) = node
        .enqueue_file_channel_progress_expiring_if(
            first_group,
            &path,
            FileKind::Media,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    let (_, repeated) = node
        .enqueue_file_channel_progress_expiring_if(
            first_group,
            &path,
            FileKind::Media,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    let (_, different_group) = node
        .enqueue_file_channel_progress_expiring_if(
            second_group,
            &path,
            FileKind::Media,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    assert_eq!(first, repeated);
    assert_ne!(first, different_group);
    assert_eq!(node.read_media(first).unwrap(), bytes);
    assert_eq!(node.channel_history(first_group, 10).unwrap().len(), 2);
    node.clear_conversation(first_group).unwrap();
    assert!(node.read_media(first).is_none());
    assert_eq!(node.read_media(different_group).unwrap(), bytes);
}

#[tokio::test]
async fn sender_can_recall_pending_ordinary_attachment() {
    let ad = tempfile::tempdir().unwrap();
    let peer = Account::generate();
    let target = peer.account_id();
    let announce = crate::discovery::Announce::new_with_account(
        &DeviceIdentity::generate(),
        &peer,
        "offline",
        4000,
    );
    let (a, _, _) = super::test_support::node_with_files(
        ad.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &announce,
    );
    let attachment = ad.path().join("report.txt");
    std::fs::write(&attachment, b"draft").unwrap();
    let (pending, _) = a
        .enqueue_file_to_account(&target, &attachment, FileKind::File)
        .await
        .unwrap();
    let has_pending_delivery = || {
        a.delivery
            .lock()
            .unwrap()
            .file_card(pending)
            .unwrap()
            .destinations
            .iter()
            .any(|destination| destination.active)
    };
    assert!(has_pending_delivery());
    a.recall_account(&target, pending).await.unwrap();
    assert!(!has_pending_delivery());
    assert!(
        a.account_history(&target, 10)
            .unwrap()
            .iter()
            .any(|row| row.id == pending && row.recalled && row.file.is_none())
    );
}

#[tokio::test]
async fn v2_sticker_media_delivers_label_after_source_removal_without_receiver_installation() {
    use crate::discovery::Announce;
    use tokio::net::TcpListener;
    let ad = tempfile::tempdir().unwrap();
    let bd = tempfile::tempdir().unwrap();
    let alice = DeviceIdentity::generate();
    let aa = Account::generate();
    let bob = DeviceIdentity::generate();
    let bob_account = Account::generate();
    let bob_secret = bob.secret_bytes();
    let bob_account_secret = bob_account.secret_bytes();
    let target = bob_account.account_id();
    let ap = Announce::new_with_account(&alice, &aa, "Alice", 4000);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bp = Announce::new_with_account(
        &bob,
        &bob_account,
        "Bob",
        listener.local_addr().unwrap().port(),
    );
    let (a, _, _) = super::test_support::node_with_files(ad.path(), alice, aa, &bp);
    let (b, _, mut received) =
        super::test_support::node_with_files(bd.path(), bob, bob_account, &ap);
    let (legacy_path, bytes) = sticker(ad.path(), 0);
    let name = "mt-sticker-v2-cGFjazpjYXRzOmNhbG0K8J-ZggrpnZnkuIvlv4M.png";
    let path = ad.path().join(name);
    std::fs::rename(legacy_path, &path).unwrap();
    // Accept while the receiver is not serving. No source path is needed afterward.
    let (id, file) = a
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    let (second_id, reused) = a
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    assert_eq!(
        file, reused,
        "two accepted messages share one verified transfer"
    );
    std::fs::remove_file(&path).unwrap();
    let serving = tokio::spawn(b.clone().run_accept_loop(listener));
    a.flush_delivery(id).await;
    a.flush_file_delivery(id).await;
    a.flush_delivery(second_id).await;
    a.flush_file_delivery(second_id).await;
    let offer = tokio::time::timeout(std::time::Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(offer.media);
    assert_eq!(offer.name, name);
    assert_eq!(offer.file_conv, file);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if b.read_media(file).as_deref() == Some(bytes.as_slice()) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("automatic sticker bytes become durable without installing a pack");
    // Existing peers can decode this as ordinary MFM3 media, without new enum tags.
    assert!(matches!(
        b.files.lock().unwrap().manifest(file).unwrap(),
        Some(crate::file::AnyManifest::V3(_))
    ));
    assert!(
        b.recall_account(&a.account_id(), id).await.is_err(),
        "a recipient cannot recall the sender's sticker"
    );
    a.recall_account(&target, id).await.unwrap();
    assert!(
        b.account_history(&a.account_id(), 10)
            .unwrap()
            .iter()
            .any(|row| row.id == id && row.recalled && row.file.is_none()),
        "the authenticated sender recall hides sticker media on the recipient"
    );
    assert!(
        b.account_history(&a.account_id(), 10)
            .unwrap()
            .iter()
            .any(|row| row.id == second_id
                && !row.recalled
                && row
                    .file
                    .as_ref()
                    .is_some_and(|media| media.file_conv == file)),
        "recalling the first message preserves the recipient's second reference"
    );
    serving.abort();
    let _ = serving.await;
    b.runtime_work.close();
    tokio::time::timeout(std::time::Duration::from_secs(5), b.runtime_work.drain())
        .await
        .expect("recipient sticker fixture must drain admitted work before reopen");
    drop(b);
    let reopened = open(
        bd.path(),
        DeviceIdentity::from_secret_bytes(bob_secret.0, bob_secret.1),
        Account::from_secret_bytes(bob_account_secret),
    );
    assert_eq!(reopened.read_media(file).unwrap(), bytes);
    let rows = reopened.account_history(&a.account_id(), 10).unwrap();
    let media = rows
        .iter()
        .find(|row| row.id == second_id)
        .unwrap()
        .file
        .as_ref()
        .unwrap();
    assert_eq!(media.name, name);
    let metadata = crate::file::sticker::from_name(&media.name).unwrap();
    assert_eq!(metadata.label.as_deref(), Some("静下心"));
    a.runtime_work.close();
    reopened.runtime_work.close();
    tokio::time::timeout(std::time::Duration::from_secs(5), a.runtime_work.drain())
        .await
        .expect("sender sticker fixture must drain admitted work");
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        reopened.runtime_work.drain(),
    )
    .await
    .expect("reopened recipient sticker fixture must drain admitted work");
}

#[tokio::test]
async fn sticker_alias_after_chunk_reclamation_gets_exact_completion_control() {
    use crate::discovery::Announce;
    use tokio::net::TcpListener;
    let ad = tempfile::tempdir().unwrap();
    let bd = tempfile::tempdir().unwrap();
    let alice = DeviceIdentity::generate();
    let aa = Account::generate();
    let bob = DeviceIdentity::generate();
    let bob_account = Account::generate();
    let target = bob_account.account_id();
    let ap = Announce::new_with_account(&alice, &aa, "Alice", 4000);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bp = Announce::new_with_account(
        &bob,
        &bob_account,
        "Bob",
        listener.local_addr().unwrap().port(),
    );
    let (a, _, _) = super::test_support::node_with_files(ad.path(), alice, aa, &bp);
    let (b, _, _) = super::test_support::node_with_files(bd.path(), bob, bob_account, &ap);
    let (path, bytes) = sticker(ad.path(), 0);
    let (first, file) = a
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    let manifest = match a
        .files
        .lock()
        .unwrap()
        .manifest(file)
        .unwrap()
        .unwrap()
        .clone()
    {
        crate::file::AnyManifest::V3(manifest) => manifest,
        _ => unreachable!(),
    };
    let serving = tokio::spawn(b.clone().run_accept_loop(listener));
    flush_sticker_offer_fixture(&a, &b, first).await;
    a.flush_file_delivery(first).await;
    assert_eq!(b.read_media(file).as_deref(), Some(bytes.as_slice()));
    assert!(
        b.log.lock().unwrap().events(&file).unwrap().is_empty(),
        "first completion reclaims receiver chunks"
    );
    let prior = b.delivery.lock().unwrap().cards_for_file(file);
    assert_eq!(prior.len(), 1);
    assert!(b.delivery.lock().unwrap().file_completed(prior[0].id));
    let peer = a.routing_peer(&bp.user_id).unwrap();
    let second = a
        .accept_staged_manifest(
            &[peer],
            super::conversation::account_conversation_id(&a.account_id(), &target),
            Some(target),
            &manifest,
        )
        .unwrap();
    flush_sticker_offer_fixture(&a, &b, second).await;
    let cards = b.delivery.lock().unwrap().cards_for_file(file);
    assert_eq!(cards.len(), 2);
    let alias = cards.iter().find(|card| card.id != prior[0].id).unwrap();
    let controls = b.file_consent_events(&ap.public()).unwrap();
    assert!(
        controls
            .iter()
            .filter_map(super::file_consent::Decision::open)
            .any(|decision| { decision.manifest == alias.id && decision.completion.is_some() }),
        "a new manifest must publish its own signed completion after durable-cache reuse"
    );
    assert!(b.delivery.lock().unwrap().file_completed(alias.id));
    serving.abort();
    let _ = serving.await;
}

#[tokio::test]
async fn sticker_alias_completion_requires_verified_bytes_and_retained_matching_ancestry() {
    use crate::discovery::Announce;
    use tokio::net::TcpListener;
    let ad = tempfile::tempdir().unwrap();
    let bd = tempfile::tempdir().unwrap();
    let alice = DeviceIdentity::generate();
    let aa = Account::generate();
    let bob = DeviceIdentity::generate();
    let bob_account = Account::generate();
    let target = bob_account.account_id();
    let ap = Announce::new_with_account(&alice, &aa, "Alice", 4000);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bp = Announce::new_with_account(
        &bob,
        &bob_account,
        "Bob",
        listener.local_addr().unwrap().port(),
    );
    let (a, _, _) = super::test_support::node_with_files(ad.path(), alice, aa, &bp);
    let (b, _, _) = super::test_support::node_with_files(bd.path(), bob, bob_account, &ap);
    let (path, bytes) = sticker(ad.path(), 0);
    let (first, file) = a
        .enqueue_file_to_account(&target, &path, FileKind::Media)
        .await
        .unwrap();
    let manifest = match a
        .files
        .lock()
        .unwrap()
        .manifest(file)
        .unwrap()
        .unwrap()
        .clone()
    {
        crate::file::AnyManifest::V3(manifest) => manifest,
        _ => unreachable!(),
    };
    let serving = tokio::spawn(b.clone().run_accept_loop(listener));
    flush_sticker_offer_fixture(&a, &b, first).await;
    a.flush_file_delivery(first).await;
    assert_eq!(b.read_media(file).as_deref(), Some(bytes.as_slice()));
    assert!(
        b.log.lock().unwrap().events(&file).unwrap().is_empty(),
        "first completion reclaims receiver chunks"
    );
    let prior = b.delivery.lock().unwrap().cards_for_file(file);
    assert_eq!(prior.len(), 1);
    assert!(b.delivery.lock().unwrap().file_completed(prior[0].id));
    let peer = a.routing_peer(&bp.user_id).unwrap();
    let second = a
        .accept_staged_manifest(
            &[peer],
            super::conversation::account_conversation_id(&a.account_id(), &target),
            Some(target),
            &manifest,
        )
        .unwrap();
    b.media
        .store_bytes(file, manifest.v2.name.as_str(), b"corrupted cache")
        .unwrap();
    flush_sticker_offer_fixture(&a, &b, second).await;
    let cards = b.delivery.lock().unwrap().cards_for_file(file);
    assert_eq!(cards.len(), 2);
    let alias = cards.iter().find(|card| card.id != prior[0].id).unwrap();
    let name = manifest.v2.name.as_str();
    assert!(
        !b.complete_sticker_aliases(file).unwrap(),
        "corrupted durable bytes cannot complete an alias"
    );
    assert!(!b.delivery.lock().unwrap().file_completed(alias.id));
    b.media.remove(file).unwrap();
    assert!(
        !b.complete_sticker_aliases(file).unwrap(),
        "a cache index without bytes is insufficient"
    );
    b.media.store_bytes(file, name, &bytes).unwrap();
    let original_row = b
        .received_files
        .lock()
        .unwrap()
        .entry(prior[0].id)
        .unwrap()
        .unwrap();
    b.received_files
        .lock()
        .unwrap()
        .remove_where(|row| row.event_id == prior[0].id)
        .unwrap();
    assert!(
        !b.complete_sticker_aliases(file).unwrap(),
        "the completed original manifest must remain retained"
    );
    for mismatch in 0..4 {
        let mut row = original_row.clone();
        match mismatch {
            0 => row.conversation = crate::eventlog::ConversationId::new([91; 32]),
            1 => row.from = "unrelated-source".to_owned(),
            2 => {
                row.plaintext =
                    crate::expiry::wrap(&row.plaintext, Some(super::node::now_millis() + 60_000))
            }
            _ => {
                let mut incompatible = manifest.clone();
                incompatible.v2.checksum[0] ^= 1;
                row.plaintext = incompatible.encode();
            }
        }
        b.received_files
            .lock()
            .unwrap()
            .record_durable(&row)
            .unwrap();
        assert!(
            !b.complete_sticker_aliases(file).unwrap(),
            "mismatched retained row {mismatch} cannot provide ancestry"
        );
        assert!(!b.delivery.lock().unwrap().file_completed(alias.id));
        b.received_files
            .lock()
            .unwrap()
            .remove_where(|row| row.event_id == prior[0].id)
            .unwrap();
    }
    b.received_files
        .lock()
        .unwrap()
        .record_durable(&original_row)
        .unwrap();
    b.delivery
        .lock()
        .unwrap()
        .erase_file(prior[0].conversation, prior[0].id)
        .unwrap();
    assert!(
        !b.complete_sticker_aliases(file).unwrap(),
        "erased completion is not reusable ancestry"
    );
    assert!(!b.delivery.lock().unwrap().file_completed(alias.id));
    serving.abort();
    let _ = serving.await;
}

#[tokio::test]
async fn installed_sticker_headers_complete_exact_offer_without_image_transfer() {
    use crate::discovery::Announce;
    use crate::eventlog::sync::SyncStore;
    use tokio::net::TcpListener;
    for chunk_count in [1, 3] {
        let ad = tempfile::tempdir().unwrap();
        let bd = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let aa = Account::generate();
        let bob = DeviceIdentity::generate();
        let bob_account = Account::generate();
        let target = bob_account.account_id();
        let ap = Announce::new_with_account(&alice, &aa, "Alice", 4000);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bp = Announce::new_with_account(
            &bob,
            &bob_account,
            "Bob",
            listener.local_addr().unwrap().port(),
        );
        let (a, _, _) = super::test_support::node_with_files(ad.path(), alice, aa, &bp);
        let (b, _, _) = super::test_support::node_with_files(bd.path(), bob, bob_account, &ap);
        let (path, mut bytes) = sticker(ad.path(), 0);
        if chunk_count > 1 {
            // Valid PNG trailing bytes exercise original-author parent chains.
            bytes.resize(crate::file::CHUNK_SIZE * (chunk_count - 1) + 1, 0);
            std::fs::write(&path, &bytes).unwrap();
        }
        let mut replaced = bytes.clone();
        replaced.push(19);
        b.register_sticker_source(path.file_name().unwrap().to_str().unwrap(), &replaced)
            .unwrap();
        let (id, file) = a
            .enqueue_file_to_account(&target, &path, FileKind::Media)
            .await
            .unwrap();
        let serving = tokio::spawn(b.clone().run_accept_loop(listener));
        flush_sticker_offer_fixture(&a, &b, id).await;
        let card = a.delivery.lock().unwrap().file_card(id).unwrap().clone();
        let destination = card.destinations.first().unwrap();
        let manifest = destination.binding.event_id;
        let proofs = a.sticker_chunk_proof(file).unwrap().unwrap();
        assert_eq!(proofs.len(), chunk_count);
        assert!(proofs.iter().all(|event| event.ciphertext.is_empty()));
        assert!(b.read_media(file).is_none());
        let unrelated = DeviceIdentity::generate().public();
        assert!(
            b.sync_store(&unrelated)
                .lock()
                .unwrap()
                .sticker_file_consent(&file, &manifest, proofs.clone())
                .unwrap()
                .is_none()
        );
        assert!(
            b.sync_store(&ap.public())
                .lock()
                .unwrap()
                .sticker_file_consent(
                    &file,
                    &crate::eventlog::EventId::new([237; 32]),
                    proofs.clone()
                )
                .unwrap()
                .is_none()
        );
        let control = b
            .sync_store(&ap.public())
            .lock()
            .unwrap()
            .sticker_file_consent(&file, &manifest, proofs.clone())
            .unwrap()
            .unwrap();
        assert!(
            super::file_consent::Decision::open(&control)
                .unwrap()
                .completion
                .is_none()
        );
        assert!(b.read_media(file).is_none());
        b.register_sticker_source(path.file_name().unwrap().to_str().unwrap(), &bytes)
            .unwrap();
        let mut tampered = proofs.clone();
        tampered.last_mut().unwrap().sig[0] ^= 1;
        let control = b
            .sync_store(&ap.public())
            .lock()
            .unwrap()
            .sticker_file_consent(&file, &manifest, tampered)
            .unwrap()
            .unwrap();
        assert!(
            super::file_consent::Decision::open(&control)
                .unwrap()
                .completion
                .is_none()
        );
        assert!(b.read_media(file).is_none());
        assert!(b.log.lock().unwrap().events(&file).unwrap().is_empty());
        let control = b
            .sync_store(&ap.public())
            .lock()
            .unwrap()
            .sticker_file_consent(&file, &manifest, proofs)
            .unwrap()
            .unwrap();
        assert_eq!(b.read_media(file).as_deref(), Some(bytes.as_slice()));
        a.accept_file_consent_event(&control, &bp.public()).unwrap();
        assert!(a.recipient_completed_file(&card, destination).unwrap());
        assert!(b.log.lock().unwrap().events(&file).unwrap().is_empty());
        serving.abort();
        let _ = serving.await;
    }
}

#[tokio::test]
async fn installed_sticker_wire_reuse_and_legacy_mismatch_fallback() {
    use crate::discovery::Announce;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    // Matching installed bytes skip all ciphertext. Replaced artwork and older
    // endpoints retain the ordinary transfer path.
    for (matching, legacy) in [(true, false), (false, false), (true, true)] {
        let ad = tempfile::tempdir().unwrap();
        let bd = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let aa = Account::generate();
        let bob = DeviceIdentity::generate();
        let bob_account = Account::generate();
        let target = bob_account.account_id();
        let ap = Announce::new_with_account(&alice, &aa, "Alice", 4000);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bp = Announce::new_with_account(
            &bob,
            &bob_account,
            "Bob",
            listener.local_addr().unwrap().port(),
        );
        let (a, _, _) = super::test_support::node_with_files(ad.path(), alice, aa, &bp);
        let (b, _, _) = super::test_support::node_with_files(bd.path(), bob, bob_account, &ap);
        let (path, bytes) = sticker(ad.path(), 0);
        let mut installed = bytes.clone();
        if !matching {
            installed.push(23);
        }
        b.register_sticker_source(path.file_name().unwrap().to_str().unwrap(), &installed)
            .unwrap();
        let (first, file) = a
            .enqueue_file_to_account(&target, &path, FileKind::Media)
            .await
            .unwrap();
        let payload_bytes = Arc::new(AtomicUsize::new(0));
        let proofs_seen = Arc::new(AtomicUsize::new(0));
        let serving = sticker_wire_server(
            b.clone(),
            listener,
            file,
            legacy,
            false,
            payload_bytes.clone(),
            proofs_seen.clone(),
        );
        a.flush_delivery(first).await;
        // A closed optional-protocol socket must release its directional permit
        // before legacy fallback can acquire the sole remaining outbound slot.
        let reserved = if legacy {
            (0..super::session_pool::MAX_DIRECTION_CONNECTIONS - 1)
                .map(|_| {
                    a.sessions
                        .try_outbound()
                        .expect("reserve other outbound slots")
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            a.flush_file_delivery(first).await;
        })
        .await
        .unwrap();
        drop(reserved);
        assert_eq!(b.read_media(file).as_deref(), Some(bytes.as_slice()));
        assert!(proofs_seen.load(Ordering::Relaxed) > 0);
        if matching && !legacy {
            assert_eq!(
                payload_bytes.load(Ordering::Relaxed),
                0,
                "matching artwork sends no image ciphertext"
            );
            let card = a.delivery.lock().unwrap().file_card(first).unwrap().clone();
            assert!(
                a.recipient_completed_file(&card, &card.destinations[0])
                    .unwrap()
            );
            let (second, reused) = a
                .enqueue_file_to_account(&target, &path, FileKind::Media)
                .await
                .unwrap();
            assert_ne!(first, second);
            assert_eq!(file, reused);
            a.flush_delivery(second).await;
            a.flush_file_delivery(second).await;
            let cards = b.delivery.lock().unwrap().cards_for_file(file);
            assert_eq!(cards.len(), 2);
            assert!(
                cards
                    .iter()
                    .all(|card| b.delivery.lock().unwrap().file_completed(card.id))
            );
            assert_eq!(payload_bytes.load(Ordering::Relaxed), 0);
        } else {
            assert!(payload_bytes.load(Ordering::Relaxed) >= bytes.len());
        }
        serving.abort();
        let _ = serving.await;
    }
}

fn sticker_wire_server(
    server_node: Arc<Node>,
    listener: tokio::net::TcpListener,
    file: crate::eventlog::ConversationId,
    legacy: bool,
    deny_image_body: bool,
    payload_counter: Arc<std::sync::atomic::AtomicUsize>,
    proof_counter: Arc<std::sync::atomic::AtomicUsize>,
) -> tokio::task::JoinHandle<()> {
    use std::sync::atomic::Ordering;
    tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let node = server_node.clone();
            let payload_counter = payload_counter.clone();
            let proof_counter = proof_counter.clone();
            connections.spawn(async move {
                let Ok(mut channel) = node.privacy_accept(stream).await else {
                    return;
                };
                let store = node.serve_sync_store(channel.peer_identity());
                while let Ok(frame) = channel.recv().await {
                    let kind = super::session::sticker_test_frame(&frame, file);
                    if kind.proof {
                        proof_counter.fetch_add(1, Ordering::Relaxed);
                    }
                    if legacy && (kind.proof || kind.signed_chunk_request) {
                        return;
                    }
                    // Both paged file rounds and exact signed chunk requests
                    // obtain bytes. Availability and proof frames do not.
                    payload_counter.fetch_add(
                        kind.payload_bytes + usize::from(kind.requests_body),
                        Ordering::Relaxed,
                    );
                    if deny_image_body && (kind.requests_body || kind.payload_bytes > 0) {
                        return;
                    }
                    match super::session::serve_wire_bytes_paged(&mut channel, &store, &frame).await
                    {
                        Ok(super::session::Served::Handled(conversation)) => {
                            node.emit_new_messages(conversation);
                            node.process_file_events(conversation);
                        }
                        _ => return,
                    }
                }
            });
        }
    })
}

#[tokio::test]
async fn installed_sticker_receiver_recovery_requests_only_authorized_headers() {
    use crate::discovery::Announce;
    use crate::eventlog::sync::SyncStore;
    use futures_util::FutureExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    for (matching, legacy) in [(true, false), (false, false), (true, true)] {
        let ad = tempfile::tempdir().unwrap();
        let bd = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let aa = Account::generate();
        let bob = DeviceIdentity::generate();
        let bob_account = Account::generate();
        let target = bob_account.account_id();
        let al = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bl = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ap = Announce::new_with_account(&alice, &aa, "Alice", al.local_addr().unwrap().port());
        let bp =
            Announce::new_with_account(&bob, &bob_account, "Bob", bl.local_addr().unwrap().port());
        let (a, _, _) = super::test_support::node_with_files(ad.path(), alice, aa, &bp);
        let (b, _, _) = super::test_support::node_with_files(bd.path(), bob, bob_account, &ap);
        let (path, bytes) = sticker(ad.path(), 0);
        let mut installed = bytes.clone();
        if !matching {
            installed.push(23);
        }
        let (id, file) = a
            .enqueue_file_to_account(&target, &path, FileKind::Media)
            .await
            .unwrap();
        let payloads = Arc::new(AtomicUsize::new(0));
        let proofs = Arc::new(AtomicUsize::new(0));
        let sender = sticker_wire_server(
            a.clone(),
            al,
            file,
            legacy,
            matching && !legacy,
            payloads.clone(),
            proofs.clone(),
        );
        let receiver = tokio::spawn(b.clone().run_accept_loop(bl));
        flush_sticker_offer_fixture(&a, &b, id).await;
        assert!(b.read_media(file).is_none());
        let (demand, _) = b.pending_sticker_sources(None, 32).unwrap();
        assert_eq!(demand.len(), 1, "accepted offscreen manifest owns demand");
        assert_eq!(demand[0].v2.file_conv, file);
        // Source preparation follows accepted metadata, without a rendered card
        // or a source willing to serve image bodies in the exact-match case.
        let _ = b.file_pull_notify.notified().now_or_never();
        b.register_sticker_source(path.file_name().unwrap().to_str().unwrap(), &installed)
            .unwrap();
        assert!(b.file_pull_notify.notified().now_or_never().is_some());
        assert_eq!(
            b.pending_sticker_sources(None, 32).unwrap().0.is_empty(),
            matching,
            "only exact cached bytes suppress preparation before completion"
        );
        let card = a.delivery.lock().unwrap().file_card(id).unwrap().clone();
        let manifest = card.destinations[0].binding.event_id;
        assert!(
            a.serve_sync_store(&DeviceIdentity::generate().public())
                .lock()
                .unwrap()
                .sticker_file_proof(&file, &manifest)
                .unwrap()
                .is_none()
        );
        assert!(
            a.serve_sync_store(&bp.public())
                .lock()
                .unwrap()
                .sticker_file_proof(&file, &crate::eventlog::EventId::new([226; 32]))
                .unwrap()
                .is_none()
        );
        tokio::time::timeout(std::time::Duration::from_secs(10), b.pull_pending_files())
            .await
            .unwrap();
        assert_eq!(b.read_media(file).as_deref(), Some(bytes.as_slice()));
        assert!(b.pending_sticker_sources(None, 32).unwrap().0.is_empty());
        if matching && !legacy {
            assert!(proofs.load(Ordering::Relaxed) > 0);
            assert_eq!(payloads.load(Ordering::Relaxed), 0);
            assert!(
                a.serve_sync_store(&bp.public())
                    .lock()
                    .unwrap()
                    .sticker_file_proof(&file, &manifest)
                    .unwrap()
                    .unwrap()
                    .iter()
                    .all(|event| event.ciphertext.is_empty())
            );
        } else {
            assert!(
                payloads.load(Ordering::Relaxed) > 0,
                "fallback requests ordinary file bytes"
            );
        }
        // Recovery publishes the same exact signed completion consumed by senders.
        let control = b
            .direct_file_consent_control(&ap.public(), file, manifest)
            .unwrap()
            .unwrap();
        a.accept_file_consent_event(&control, &bp.public()).unwrap();
        assert!(
            a.recipient_completed_file(&card, &card.destinations[0])
                .unwrap()
        );
        sender.abort();
        receiver.abort();
        let _ = sender.await;
        let _ = receiver.await;
    }
}

#[tokio::test]
async fn installed_sticker_proof_rejects_untrusted_headers_before_chunk_or_media_admission() {
    use crate::discovery::Announce;
    use crate::eventlog::{Author, ConversationId, EventId, EventKind};
    use std::sync::atomic::Ordering;
    let source_dir = tempfile::tempdir().unwrap();
    let receiver_dir = tempfile::tempdir().unwrap();
    let source_identity = DeviceIdentity::generate();
    let source_account = Account::generate();
    let receiver_identity = DeviceIdentity::generate();
    let receiver_account = Account::generate();
    let source_announce =
        Announce::new_with_account(&source_identity, &source_account, "Source", 9);
    let receiver_announce =
        Announce::new_with_account(&receiver_identity, &receiver_account, "Receiver", 9);
    let (source, _, _) = super::test_support::node_with_files(
        source_dir.path(),
        source_identity,
        source_account,
        &receiver_announce,
    );
    let (receiver, _, _) = super::test_support::node_with_files(
        receiver_dir.path(),
        receiver_identity,
        receiver_account,
        &source_announce,
    );
    let (path, mut bytes) = sticker(source_dir.path(), 0);
    bytes.resize(crate::file::CHUNK_SIZE + 1, 0);
    std::fs::write(&path, &bytes).unwrap();
    let (offer, file) = source
        .enqueue_file_to_account(&receiver.account_id(), &path, FileKind::Media)
        .await
        .unwrap();
    let event = source
        .delivery
        .lock()
        .unwrap()
        .message(offer)
        .unwrap()
        .destinations[0]
        .event
        .clone();
    receiver
        .log
        .lock()
        .unwrap()
        .append_durable(event.clone())
        .unwrap();
    receiver.process_file_events(event.conversation_id);
    let headers = source.sticker_chunk_proof(file).unwrap().unwrap();
    assert_eq!(headers.len(), 2);
    assert!(
        receiver.sticker_chunk_proof(file).unwrap().is_none(),
        "an offered manifest is not retained chunk evidence"
    );
    assert!(
        receiver
            .sticker_recovery_offer(file, &source_announce.public())
            .unwrap()
            .is_none(),
        "recovery cannot claim an uninstalled image"
    );
    assert!(
        receiver
            .reconstruct_sticker_proof(file, offer, &source_announce.public(), headers.clone())
            .unwrap()
            .is_none()
    );
    receiver
        .register_sticker_source(path.file_name().unwrap().to_str().unwrap(), &bytes)
        .unwrap();
    assert_eq!(
        receiver
            .sticker_recovery_offer(file, &source_announce.public())
            .unwrap(),
        Some(offer)
    );
    let foreign = DeviceIdentity::generate().public();
    assert!(
        receiver
            .reconstruct_sticker_proof(file, offer, &foreign, headers.clone())
            .unwrap()
            .is_none()
    );
    assert!(
        receiver
            .reconstruct_sticker_proof(
                file,
                EventId::new([91; 32]),
                &source_announce.public(),
                headers.clone()
            )
            .unwrap()
            .is_none()
    );
    assert!(
        receiver
            .reconstruct_sticker_proof(
                ConversationId::new([92; 32]),
                offer,
                &source_announce.public(),
                headers.clone()
            )
            .unwrap()
            .is_none()
    );
    assert!(
        receiver
            .reconstruct_sticker_proof(file, offer, &source_announce.public(), vec![])
            .unwrap()
            .is_none()
    );
    assert!(
        receiver
            .reconstruct_sticker_proof(
                file,
                offer,
                &source_announce.public(),
                vec![headers[0].clone(); 65]
            )
            .unwrap()
            .is_none()
    );
    receiver.delivery_suspended.store(true, Ordering::Release);
    assert!(
        receiver
            .reconstruct_sticker_proof(file, offer, &source_announce.public(), headers.clone())
            .unwrap()
            .is_none()
    );
    receiver.delivery_suspended.store(false, Ordering::Release);
    let mut invalid_proofs = Vec::new();
    let mut mutated = headers.clone();
    mutated.reverse();
    invalid_proofs.push(("out-of-order signed ancestry", mutated));
    let mut mutated = headers.clone();
    mutated[0].ciphertext.push(1);
    invalid_proofs.push(("image payload hidden in a header", mutated));
    let mut mutated = headers.clone();
    mutated[0].conversation_id = ConversationId::new([93; 32]);
    invalid_proofs.push(("another transfer scope", mutated));
    let mut mutated = headers.clone();
    mutated[0].author = Author::from_ed25519(foreign.ed25519_pub);
    invalid_proofs.push(("another signing device", mutated));
    let mut mutated = headers.clone();
    mutated[0].seq = 2;
    invalid_proofs.push(("incorrect chunk position", mutated));
    let mut mutated = headers.clone();
    mutated[0].kind = EventKind::FileManifest;
    invalid_proofs.push(("a non-chunk event kind", mutated));
    let mut mutated = headers.clone();
    mutated[0].parents.push(EventId::new([94; 32]));
    invalid_proofs.push(("an invented first parent", mutated));
    let mut mutated = headers.clone();
    mutated[1].parents.clear();
    invalid_proofs.push(("a broken later parent", mutated));
    let mut mutated = headers.clone();
    mutated[1].sig[0] ^= 1;
    invalid_proofs.push(("a forged original-author signature", mutated));
    let mut mutated = headers.clone();
    mutated[1].id = EventId::new([95; 32]);
    invalid_proofs.push(("an invalid original event ID", mutated));
    for (case, invalid) in invalid_proofs {
        assert!(
            receiver
                .reconstruct_sticker_proof(file, offer, &source_announce.public(), invalid)
                .unwrap()
                .is_none(),
            "{case}"
        );
        assert!(
            receiver
                .log
                .lock()
                .unwrap()
                .events(&file)
                .unwrap()
                .is_empty(),
            "rejected proof must not admit partial chunks"
        );
        assert!(
            receiver.read_media(file).is_none(),
            "rejected proof must not expose artwork"
        );
    }
    let rebuilt = receiver
        .reconstruct_sticker_proof(file, offer, &source_announce.public(), headers.clone())
        .unwrap()
        .unwrap();
    let retained: Vec<_> = source
        .log
        .lock()
        .unwrap()
        .events(&file)
        .unwrap()
        .into_iter()
        .collect();
    assert_eq!(
        rebuilt, retained,
        "valid local bytes must reproduce the exact signed ciphertext events"
    );
    assert!(
        receiver
            .log
            .lock()
            .unwrap()
            .events(&file)
            .unwrap()
            .is_empty(),
        "reconstruction alone is not durable admission"
    );
    assert!(receiver.read_media(file).is_none());
    let crate::file::AnyManifest::V3(base) = source
        .files
        .lock()
        .unwrap()
        .manifest(file)
        .unwrap()
        .unwrap()
        .clone()
    else {
        panic!("fixture must use deployed MFM3")
    };
    for case in 0..3 {
        let mut alternate = base.clone();
        alternate.v2.file_conv = ConversationId::new([101 + case; 32]);
        if case == 1 {
            alternate.v2.name = "ordinary-image.png".into();
        }
        if case == 2 {
            alternate.v2.chunk_size = (crate::file::CHUNK_SIZE / 2) as u32;
            alternate.v2.chunk_count =
                bytes.len().div_ceil(alternate.v2.chunk_size as usize) as u32;
            alternate.v2.chunk_hashes = bytes
                .chunks(alternate.v2.chunk_size as usize)
                .map(crate::file::file_checksum)
                .collect();
        }
        let alternate_file = alternate.v2.file_conv;
        let wire = if case == 0 {
            alternate.v2.chunk_hashes.clear();
            crate::file::FileManifestV4 { v3: alternate }.encode()
        } else {
            alternate.encode()
        };
        source
            .append_event(
                event.conversation_id,
                EventKind::FileManifest,
                crate::dm::seal(
                    &source.identity,
                    &receiver.identity.public().x25519_pub,
                    &wire,
                )
                .unwrap(),
            )
            .unwrap();
        let next_offer = source
            .log
            .lock()
            .unwrap()
            .events(&event.conversation_id)
            .unwrap()
            .last()
            .cloned()
            .unwrap();
        receiver
            .log
            .lock()
            .unwrap()
            .append_durable(next_offer.clone())
            .unwrap();
        receiver.process_file_events(next_offer.conversation_id);
        assert!(
            receiver
                .files
                .lock()
                .unwrap()
                .manifest(alternate_file)
                .unwrap()
                .is_some(),
            "alternate media is a valid admitted offer"
        );
        assert!(
            receiver
                .reconstruct_sticker_proof(
                    alternate_file,
                    next_offer.id,
                    &source_announce.public(),
                    headers.clone()
                )
                .unwrap()
                .is_none(),
            "unsupported format, ordinary image intent and nonstandard chunk size retain normal transfer fallback"
        );
        assert!(receiver.read_media(alternate_file).is_none());
    }
}

#[tokio::test]
async fn installed_sticker_header_export_refuses_unsupported_manifests_and_foreign_authors() {
    use crate::eventlog::{ConversationId, Event, EventKind};
    use crate::file::{AnyManifest, FileManifestV4};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let node = open(
        dir.path(),
        DeviceIdentity::generate(),
        Account::from_secret_bytes(account.secret_bytes()),
    );
    let (path, _) = sticker(dir.path(), 0);
    let (_, original) = node
        .enqueue_file_to_account(&account.account_id(), &path, FileKind::Media)
        .await
        .unwrap();
    let manifest = node
        .files
        .lock()
        .unwrap()
        .manifest(original)
        .unwrap()
        .unwrap()
        .clone();
    let AnyManifest::V3(base) = manifest else {
        panic!("fixture must use deployed MFM3")
    };
    let install = |manifest: AnyManifest| {
        let bytes = match manifest {
            AnyManifest::V3(value) => value.encode(),
            AnyManifest::V4(value) => value.encode(),
            _ => panic!("fixture manifest"),
        };
        let host =
            super::conversation::account_conversation_id(&node.account_id(), &node.account_id());
        let original = node.build_personal_manifest_proof(host, 0, &bytes).unwrap();
        node.account_file_proofs
            .lock()
            .unwrap()
            .insert(original.clone())
            .unwrap();
        let row = super::received_log::ReceivedEntry {
            event_id: original.id,
            conversation: host,
            from: node.user_id(),
            wall_clock: 0,
            plaintext: bytes,
        };
        node.received_files
            .lock()
            .unwrap()
            .record_file_with_reception(&row, Some(&original), None)
            .unwrap();
    };
    let mut unsupported = base.clone();
    unsupported.v2.file_conv = ConversationId::new([71; 32]);
    unsupported.v2.chunk_hashes.clear();
    install(AnyManifest::V4(FileManifestV4 { v3: unsupported }));
    assert!(
        node.sticker_chunk_proof(ConversationId::new([71; 32]))
            .unwrap()
            .is_none(),
        "unsupported proof format keeps ordinary transfer fallback"
    );
    let mut missing = base.clone();
    missing.v2.file_conv = ConversationId::new([72; 32]);
    install(AnyManifest::V3(missing));
    assert!(
        node.sticker_chunk_proof(ConversationId::new([72; 32]))
            .unwrap()
            .is_none(),
        "a manifest cannot substitute for missing signed chunks"
    );
    let mut ordinary = base.clone();
    ordinary.v2.file_conv = ConversationId::new([73; 32]);
    ordinary.kind = FileKind::File;
    // A reserved sticker name requires media intent at admission. Use a valid
    // ordinary offer to exercise the independent proof-reuse rejection below.
    ordinary.v2.name = "ordinary-file.png".into();
    install(AnyManifest::V3(ordinary));
    assert!(
        node.sticker_chunk_proof(ConversationId::new([73; 32]))
            .unwrap()
            .is_none(),
        "ordinary file offers do not opt into sticker proof reuse"
    );
    let foreign = DeviceIdentity::generate();
    let mut copied = base;
    copied.v2.file_conv = ConversationId::new([74; 32]);
    let ciphertext = node.log.lock().unwrap().events(&original).unwrap()[0]
        .ciphertext
        .clone();
    let event = Event::new(
        &foreign,
        copied.v2.file_conv,
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        ciphertext,
    );
    let parent = event.id;
    node.log.lock().unwrap().append_durable(event).unwrap();
    install(AnyManifest::V3(copied));
    assert!(
        node.sticker_chunk_proof(ConversationId::new([74; 32]))
            .unwrap()
            .is_none(),
        "retaining another author's ciphertext does not let this node export it as its own signed proof"
    );
    let file = ConversationId::new([74; 32]);
    let surplus = Event::new(
        &foreign,
        file,
        2,
        vec![parent],
        2,
        0,
        EventKind::Message,
        vec![1],
    );
    node.log.lock().unwrap().append_durable(surplus).unwrap();
    let body_reads = || {
        node.log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts()
    };
    let before = body_reads();
    assert!(node.sticker_chunk_proof(file).unwrap().is_none());
    assert_eq!(
        body_reads(),
        before,
        "a chain longer than the manifest must be rejected before reading chunk bodies"
    );
}

// These exact-offer tests deliberately keep the source file worker stopped.
// Drive only the existing message fanout until the real receiver records that
// manifest; image/chunk assertions remain owned by each individual scenario.
async fn flush_sticker_offer_fixture(
    source: &Arc<Node>,
    receiver: &Arc<Node>,
    id: crate::eventlog::EventId,
) {
    let manifest = source
        .delivery
        .lock()
        .unwrap()
        .file_card(id)
        .unwrap()
        .destinations
        .iter()
        .find(|destination| destination.binding.device == receiver.identity.public())
        .expect("the exact receiver is an admitted file destination")
        .binding
        .event_id;
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            source.flush_delivery(id).await;
            if receiver
                .delivery
                .lock()
                .unwrap()
                .file_card(manifest)
                .is_some()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    })
    .await
    .expect("normal bounded manifest fanout must finish before the sticker proof scenario");
}
