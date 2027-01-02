use super::*;
use crate::{eventlog::LogError, identity::account::Account};

fn open_sibling(dir: &std::path::Path, account: &Account) -> Arc<Node> {
    use crate::{discovery::Roster, identity::device::DeviceIdentity};
    use std::sync::Mutex;
    use tokio::sync::mpsc;
    let (dm, _) = mpsc::unbounded_channel();
    let (channel, _) = mpsc::unbounded_channel();
    let (file, _) = mpsc::unbounded_channel();
    Node::open_with_account(
        DeviceIdentity::generate(),
        Account::from_secret_bytes(account.secret_bytes()),
        Arc::new(Mutex::new(Roster::default())),
        dm,
        channel,
        file,
        &dir.join("events.log"),
        &dir.join("sent.log"),
        "pw",
    )
    .unwrap()
}

pub(super) fn sibling_nodes() -> (tempfile::TempDir, Arc<Node>, Arc<Node>) {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = open_sibling(&dir.path().join("source"), &account);
    let receiver = open_sibling(&dir.path().join("receiver"), &account);
    for (owner, other) in [(&source, &receiver), (&receiver, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(super::super::account_devices::AccountDevice {
                public: other.identity.public(),
                certificate: account.certify(&other.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    (dir, source, receiver)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_delete_allows_sibling_channel_export_and_blocking_work_retirement() {
    let (_dir, source, receiver) = sibling_nodes();
    let channel = source
        .create_channel("Concurrent archive", vec![receiver.identity.public()])
        .await
        .unwrap();
    let deleted = source
        .enqueue_channel_message_reply_expiring_if(
            channel,
            b"delete locally",
            None,
            None,
            |commit| commit(),
        )
        .unwrap();
    let retained = source
        .enqueue_channel_message_reply_expiring_if(
            channel,
            b"retain locally",
            None,
            None,
            |commit| commit(),
        )
        .unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = std::sync::Mutex::new(release_rx);
    *source.before_sent_delete_hook.lock().unwrap() = Some(Box::new(move || {
        entered_tx.send(()).unwrap();
        release_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .expect("release paused deletion");
    }));
    let deleting_node = source.clone();
    let deletion = tokio::spawn(async move {
        deleting_node
            .account_blocking(move |node| node.delete_message(channel, deleted, false))
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), entered_rx)
        .await
        .unwrap()
        .unwrap();

    // An archive reader takes sentlog before recovered IDs. Detect the opposite
    // ownership before starting it, so a regression fails without wedging a
    // blocking worker (which an async timeout cannot cancel).
    if source.recovered_sent_ids.try_lock().is_err() {
        release_tx.send(()).unwrap();
        deletion.await.unwrap().unwrap();
        panic!("deletion retained recovered IDs before acquiring the sent log");
    }
    let peer = receiver.identity.public();
    let exported = source
        .account_blocking(move |node| {
            node.prepare_account_export(&peer, None, true, false, AccountSyncVersion::V2)
        })
        .await
        .unwrap();
    assert_eq!(exported.0.len(), 1);
    assert_eq!(exported.0[0].id(), *retained.as_bytes());

    source.runtime_work.close();
    let retired_early =
        tokio::time::timeout(Duration::from_millis(50), source.runtime_work.drain())
            .await
            .is_ok();
    release_tx.send(()).unwrap();
    assert_eq!(deletion.await.unwrap().unwrap(), 1);
    tokio::time::timeout(Duration::from_secs(2), source.runtime_work.drain())
        .await
        .expect("completed deletion must release retirement admission");
    assert!(!retired_early, "retirement escaped the admitted deletion");
    let history = source.channel_history(channel, 10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, retained);
    assert!(source.log.lock().unwrap().has(&deleted).unwrap());
}

pub(super) fn sibling_peer(
    receiver: &Node,
    source: &Node,
    address: std::net::SocketAddr,
) -> PeerRecord {
    receiver.roster.lock().unwrap().update(
        &crate::discovery::Announce::new_with_account(
            &source.identity,
            &source.account,
            "source",
            address.port(),
        ),
        address.ip(),
        &receiver.user_id(),
    );
    receiver.routing_peer(&source.user_id()).unwrap()
}

fn reusable_sibling_peer(
    directory: &std::path::Path,
    receiver: &Node,
    source: &Node,
    address: std::net::SocketAddr,
) -> PeerRecord {
    let announce = source.signed_announce("source", address.port());
    source
        .configure_privacy(
            &directory.join("source"),
            "pw",
            &announce,
            Arc::new(crate::discovery::visibility::DiscoveryVisibility::new(true)),
        )
        .unwrap();
    receiver
        .roster
        .lock()
        .unwrap()
        .update(&announce, address.ip(), &receiver.user_id());
    receiver.routing_peer(&source.user_id()).unwrap()
}

// Old implementations close on optional session/Favorites tags before accepting
// the original one-shot request. Keep downgrade fixtures explicit about probes.
pub(super) async fn accept_legacy_account_request(
    listener: &tokio::net::TcpListener,
    node: &Arc<Node>,
) -> (SecureChannel<TcpStream>, Vec<u8>) {
    accept_legacy_account_request_inner(listener, node, false).await
}

// Only the policy-invalidation fixture permits a connection to retire during
// handshake or before its first request. No partial frame or request error is ignored.
pub(super) async fn accept_legacy_request_after_policy_retirement(
    listener: &tokio::net::TcpListener,
    node: &Arc<Node>,
) -> (SecureChannel<TcpStream>, Vec<u8>) {
    accept_legacy_account_request_inner(listener, node, true).await
}

fn clean_legacy_probe_retirement(error: &crate::transport::TransportError) -> bool {
    matches!(error, crate::transport::TransportError::Io(error)
        if error.kind() == std::io::ErrorKind::UnexpectedEof
            && error.to_string() == "transport closed at frame boundary")
}

// The SDK maps an abort after any header or payload byte to InvalidData.
// Windows can report WSAECONNABORTED and macOS can report ECONNRESET
// instead of EOF on the initial read of a retired authenticated policy probe.
// Only the policy fixture allows these raw errors before the first frame.
fn retired_policy_probe(error: &crate::transport::TransportError) -> bool {
    clean_legacy_probe_retirement(error)
        || matches!(error, crate::transport::TransportError::Io(error)
            if (cfg!(windows) && error.raw_os_error() == Some(10053))
                || (cfg!(target_os = "macos") && error.raw_os_error() == Some(54)))
}

fn retired_legacy_handshake(error: &crate::transport::TransportError) -> bool {
    clean_legacy_probe_retirement(error)
        || matches!(error, crate::transport::TransportError::Io(error)
            if matches!(error.kind(), std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted))
}

async fn accept_legacy_account_request_inner(
    listener: &tokio::net::TcpListener,
    node: &Arc<Node>,
    allow_retired_probe: bool,
) -> (SecureChannel<TcpStream>, Vec<u8>) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let mut channel = match node.privacy_accept(stream).await {
            Ok(channel) => channel,
            Err(error) if allow_retired_probe && retired_legacy_handshake(&error) => continue,
            Err(error) => panic!("legacy fixture handshake failed: {error}"),
        };
        let bytes = match channel.recv().await {
            Ok(bytes) => bytes,
            Err(error) if allow_retired_probe && retired_policy_probe(&error) => continue,
            Err(error) => panic!("legacy fixture failed before its first request: {error}"),
        };
        if matches!(
            AccountHistoryFrame::decode_versioned(&bytes),
            Some((
                _,
                AccountHistoryFrame::SessionRequest { .. }
                    | AccountHistoryFrame::FavoritesRequest { .. }
                    | AccountHistoryFrame::DocumentsRequest { .. }
                    | AccountHistoryFrame::AttachmentRequestChecked { .. }
            ))
        ) {
            continue;
        }
        return (channel, bytes);
    }
}

#[tokio::test]
async fn policy_fixture_accepts_a_valid_request_after_an_abandoned_noise_probe() {
    let (_dir, source, receiver) = sibling_nodes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let expected_account = source.account_id();
    let server_source = source.clone();
    let server = tokio::spawn(async move {
        let (_, bytes) =
            accept_legacy_request_after_policy_retirement(&listener, &server_source).await;
        assert!(matches!(AccountHistoryFrame::decode(&bytes),
            Some(AccountHistoryFrame::Request { account_id, .. }) if account_id == expected_account));
    });
    // Policy cancellation can retire a dial before or after Noise authentication.
    drop(TcpStream::connect(address).await.unwrap());
    let retired = receiver
        .privacy_sync_dial(address, &source.identity.public())
        .await
        .unwrap();
    drop(retired);
    let mut valid = receiver
        .privacy_sync_dial(address, &source.identity.public())
        .await
        .unwrap();
    send_frame(
        &mut valid,
        AccountSyncVersion::V2,
        &AccountHistoryFrame::Request {
            version: 2,
            account_id: source.account_id(),
            cursor: None,
            known_digest: [0; 32],
            wanted: DeviceSyncPolicy::default(),
        },
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn policy_fixture_retirement_rejects_truncated_frame_headers_and_payloads() {
    for bytes in [&[0u8, 0][..], &[0, 0, 0, 4, 1][..]] {
        let mut input = bytes;
        let error = crate::transport::channel::read_frame(&mut input)
            .await
            .unwrap_err();
        assert!(!clean_legacy_probe_retirement(&error));
        assert!(!retired_policy_probe(&error));
        assert!(!retired_legacy_handshake(&error));
    }
    let error = crate::transport::TransportError::Io(std::io::Error::new(
        std::io::ErrorKind::UnexpectedEof,
        "incomplete payload",
    ));
    assert!(!clean_legacy_probe_retirement(&error));
    assert!(!retired_legacy_handshake(&error));
}

#[test]
fn policy_fixture_preserves_partial_frame_errors_on_windows_abort() {
    use crate::transport::TransportError;
    use std::io::{Error, ErrorKind};
    let aborted = || Error::from_raw_os_error(10053);
    assert_eq!(
        retired_policy_probe(&TransportError::Io(aborted())),
        cfg!(windows)
    );
    assert!(!retired_policy_probe(&TransportError::Io(Error::new(
        ErrorKind::InvalidData,
        aborted(),
    ))));
    assert!(!retired_policy_probe(&TransportError::Io(Error::from(
        ErrorKind::ConnectionAborted,
    ))));
}

#[test]
fn policy_fixture_accepts_macos_reset_only_at_the_first_frame_boundary() {
    use crate::transport::TransportError;
    use std::io::{Error, ErrorKind};
    let reset = || Error::from_raw_os_error(54);
    assert_eq!(
        retired_policy_probe(&TransportError::Io(reset())),
        cfg!(target_os = "macos")
    );
    assert!(!retired_policy_probe(&TransportError::Io(Error::new(
        ErrorKind::InvalidData,
        reset(),
    ))));
    assert!(!retired_policy_probe(&TransportError::Io(Error::from(
        ErrorKind::ConnectionReset,
    ))));
}

#[test]
fn policy_fixture_handshake_retirement_does_not_relax_request_or_crypto_errors() {
    use crate::transport::TransportError;
    use std::io::{Error, ErrorKind};
    for kind in [
        ErrorKind::BrokenPipe,
        ErrorKind::ConnectionReset,
        ErrorKind::ConnectionAborted,
    ] {
        let error = TransportError::Io(Error::from(kind));
        assert!(retired_legacy_handshake(&error));
        assert!(
            !clean_legacy_probe_retirement(&error),
            "handshake cancellation cannot relax first-request reads"
        );
    }
    for error in [
        TransportError::Noise("invalid handshake".into()),
        TransportError::IdentityMismatch,
        TransportError::AdmissionDenied,
        TransportError::FrameTooLarge(crate::transport::MAX_FRAME + 1),
        TransportError::Io(Error::from(ErrorKind::InvalidData)),
        TransportError::Io(Error::from(ErrorKind::PermissionDenied)),
    ] {
        assert!(!retired_legacy_handshake(&error));
        assert!(!clean_legacy_probe_retirement(&error));
    }
}

// A malformed data fixture must complete capability negotiation first so the
// receiver still reaches the history/attachment assertion under test.
async fn accept_account_test_request(
    listener: &tokio::net::TcpListener,
    node: &Arc<Node>,
) -> (
    SecureChannel<TcpStream>,
    AccountSyncVersion,
    AccountHistoryFrame,
) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut channel = node.privacy_accept(stream).await.unwrap();
    let bytes = channel.recv().await.unwrap();
    let (version, frame) = AccountHistoryFrame::decode_versioned(&bytes).unwrap();
    let frame = match frame {
        AccountHistoryFrame::SessionRequest {
            request_id,
            request,
        } => {
            send_frame(
                &mut channel,
                version,
                &AccountHistoryFrame::SessionReady { request_id },
            )
            .await
            .unwrap();
            request.into_frame()
        }
        frame => frame,
    };
    (channel, version, frame)
}

#[tokio::test]
async fn account_history_pages_reuse_one_authenticated_connection() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    let (dir, source, receiver) = sibling_nodes();
    source
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    receiver
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    let contents = b"reusable sibling attachment";
    let path = dir.path().join("reuse.bin");
    std::fs::write(&path, contents).unwrap();
    let (_, file) = source
        .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let external = open_sibling(&dir.path().join("external"), &Account::generate());
    sibling_peer(&external, &source, "127.0.0.1:9".parse().unwrap());
    sibling_peer(&source, &external, "127.0.0.1:9".parse().unwrap());
    let (external_id, external_file) = external
        .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let event = external
        .delivery
        .lock()
        .unwrap()
        .message(external_id)
        .unwrap()
        .destinations[0]
        .event
        .clone();
    source
        .log
        .lock()
        .unwrap()
        .append_durable(event.clone())
        .unwrap();
    source.process_file_events(event.conversation_id);
    source
        .import_file_message_identity(
            external
                .file_message_identity_bundle(external_id)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = reusable_sibling_peer(
        dir.path(),
        &receiver,
        &source,
        listener.local_addr().unwrap(),
    );
    // The fixture's raw event insertion bypasses the verified Noise ingress.
    // Persist the peer proof after privacy bootstrap, as that ingress does.
    source
        .remember_peer(
            &external.identity.public(),
            Some(&external.signed_announce("external", 9)),
            "127.0.0.1".parse().unwrap(),
        )
        .unwrap();
    let (records, _, _) = source.export_sync_records(
        &receiver.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    );
    assert!(records.iter().any(|record| matches!(record, HistoryRecord::FileCard(card) if card.event_id == *external_id.as_bytes())), "the real external file must be eligible for sibling export before testing metadata reuse");
    let accepted = Arc::new(AtomicUsize::new(0));
    let server_accepted = accepted.clone();
    let server = tokio::spawn(async move {
        let mut sessions = tokio::task::JoinSet::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            server_accepted.fetch_add(1, Ordering::SeqCst);
            let source = source.clone();
            sessions.spawn(async move {
                let channel = source.privacy_accept(stream).await.unwrap();
                source.serve_connection(channel).await;
            });
        }
    });
    for _ in 0..3 {
        let mut rejected = false;
        receiver
            .pull_account_history_version(
                &peer,
                None,
                [0; 32],
                AccountSyncVersion::V2,
                &mut rejected,
            )
            .await
            .unwrap();
    }
    let external_host = account_conversation_id(&receiver.account_id(), &external.account_id());
    assert!(
        receiver
            .has_file_message_identity(external_host, external_id)
            .unwrap(),
        "external attachment identity metadata must arrive on the existing account socket"
    );
    assert!(!receiver.has_media(external_file));
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
    receiver.send_account_wake(&peer, 1).await.unwrap();
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
    receiver
        .pull_account_attachment(&peer, file, AccountSyncVersion::V2)
        .await
        .unwrap();
    let saved = dir.path().join("received-reuse.bin");
    receiver.save_directory_archive(file, &saved).unwrap();
    assert_eq!(std::fs::read(saved).unwrap(), contents);
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn account_legacy_v2_rejects_one_session_probe_then_keeps_one_shot_requests() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    let (_dir, source, receiver) = sibling_nodes();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let accepted = Arc::new(AtomicUsize::new(0));
    let server_accepted = accepted.clone();
    let server = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            server_accepted.fetch_add(1, Ordering::SeqCst);
            let mut channel = source.privacy_accept(stream).await.unwrap();
            let bytes = channel.recv().await.unwrap();
            match AccountHistoryFrame::decode_versioned(&bytes).unwrap() {
                (_, AccountHistoryFrame::SessionRequest { .. }) => {}
                (
                    version,
                    AccountHistoryFrame::Request {
                        account_id,
                        cursor,
                        known_digest,
                        wanted,
                        ..
                    },
                ) => {
                    assert_eq!(version, AccountSyncVersion::V2);
                    source
                        .serve_account_history(
                            &mut channel,
                            version,
                            &account_id,
                            cursor,
                            known_digest,
                            wanted,
                        )
                        .await;
                }
                _ => panic!("unexpected legacy account request"),
            }
        }
    });
    for _ in 0..3 {
        let (_, _, version) = receiver
            .pull_account_history_page(&peer, None, [0; 32])
            .await
            .unwrap();
        assert_eq!(version, AccountSyncVersion::V2);
    }
    server.abort();
    let _ = server.await;
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        4,
        "one optional probe plus three legacy requests"
    );
}

#[tokio::test]
async fn account_session_ready_errors_never_retry_a_legacy_request() {
    use tokio::net::TcpListener;
    for response in ["malformed", "wrong nonce", "ready then eof"] {
        let (_dir, source, receiver) = sibling_nodes();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut channel = source.privacy_accept(stream).await.unwrap();
            let bytes = channel.recv().await.unwrap();
            let Some((version, AccountHistoryFrame::SessionRequest { mut request_id, .. })) =
                AccountHistoryFrame::decode_versioned(&bytes)
            else {
                panic!("expected optional session request");
            };
            if response == "malformed" {
                channel
                    .send(b"invalid account session reply")
                    .await
                    .unwrap();
            } else {
                if response == "wrong nonce" {
                    request_id[0] ^= 1;
                    if request_id == [0; 16] {
                        request_id[1] = 1;
                    }
                }
                send_frame(
                    &mut channel,
                    version,
                    &AccountHistoryFrame::SessionReady { request_id },
                )
                .await
                .unwrap();
            }
            drop(channel);
            assert!(
                tokio::time::timeout(Duration::from_millis(300), listener.accept())
                    .await
                    .is_err(),
                "a malformed, mismatched, or acknowledged session failure must not trigger a legacy retry"
            );
        });
        assert!(
            receiver
                .pull_account_history_page(&peer, None, [0; 32])
                .await
                .is_err()
        );
        server.await.unwrap();
    }
}

#[tokio::test]
async fn account_and_sync_reuse_separate_authenticated_connections() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    let (dir, source, receiver) = sibling_nodes();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = reusable_sibling_peer(
        dir.path(),
        &receiver,
        &source,
        listener.local_addr().unwrap(),
    );
    let accepted = Arc::new(AtomicUsize::new(0));
    let server_accepted = accepted.clone();
    let server = tokio::spawn(async move {
        let mut sessions = tokio::task::JoinSet::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            server_accepted.fetch_add(1, Ordering::SeqCst);
            let source = source.clone();
            sessions.spawn(async move {
                let channel = source.privacy_accept(stream).await.unwrap();
                source.serve_connection(channel).await;
            });
        }
    });
    receiver
        .pull_account_history_page(&peer, None, [0; 32])
        .await
        .unwrap();
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
    let conversation =
        crate::node::conversation::dm_conversation_id(&receiver.identity.public(), &peer.public);
    receiver.deliver_direct(&peer, conversation).await.unwrap();
    assert_eq!(accepted.load(Ordering::SeqCst), 2);
    receiver
        .pull_account_history_page(&peer, None, [0; 32])
        .await
        .unwrap();
    receiver.deliver_direct(&peer, conversation).await.unwrap();
    assert_eq!(accepted.load(Ordering::SeqCst), 2);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn account_sync_v2_falls_back_once_only_before_a_valid_reply() {
    use tokio::net::TcpListener;
    for valid_reply in [false, true] {
        let (_dir, source, receiver) = sibling_nodes();
        source
            .enqueue_to_account(&source.account_id(), b"legacy compatible history", None)
            .await
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
        let server_source = source.clone();
        let server = tokio::spawn(async move {
            let (mut channel, first) =
                accept_legacy_account_request(&listener, &server_source).await;
            let (version, _) = AccountHistoryFrame::decode_versioned(&first).unwrap();
            assert_eq!(version, AccountSyncVersion::V2);
            if valid_reply {
                let device = server_source
                    .linked_devices()
                    .into_iter()
                    .find(|device| device.public == server_source.identity.public())
                    .unwrap();
                send_frame(
                    &mut channel,
                    version,
                    &AccountHistoryFrame::Device { device },
                )
                .await
                .unwrap();
                drop(channel);
                assert!(
                    tokio::time::timeout(Duration::from_millis(300), listener.accept())
                        .await
                        .is_err(),
                    "a valid response forbids downgrade"
                );
            } else {
                drop(channel);
                let (mut channel, bytes) =
                    accept_legacy_account_request(&listener, &server_source).await;
                let (
                    version,
                    AccountHistoryFrame::Request {
                        account_id,
                        cursor,
                        known_digest,
                        wanted,
                        ..
                    },
                ) = AccountHistoryFrame::decode_versioned(&bytes).unwrap()
                else {
                    panic!("request");
                };
                assert_eq!(version, AccountSyncVersion::V1);
                assert!(
                    !wanted.attachments,
                    "metadata fallback must not enable bytes"
                );
                server_source
                    .serve_account_history(
                        &mut channel,
                        version,
                        &account_id,
                        cursor,
                        known_digest,
                        wanted,
                    )
                    .await;
            }
        });
        let result = receiver
            .pull_account_history_page(&peer, None, [0; 32])
            .await;
        if valid_reply {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap().2, AccountSyncVersion::V1);
            assert_eq!(
                receiver
                    .account_history(&receiver.account_id(), 10)
                    .unwrap()
                    .len(),
                1
            );
        }
        server.await.unwrap();
    }
}

#[tokio::test]
async fn account_sync_v2_personal_file_metadata_and_bytes_have_independent_categories() {
    use tokio::net::TcpListener;
    for files_only in [false, true] {
        let (dir, source, receiver) = sibling_nodes();
        source
            .set_device_sync_category(SyncCategory::Attachments, files_only)
            .unwrap();
        source
            .set_device_sync_category(SyncCategory::History, !files_only)
            .unwrap();
        receiver
            .set_device_sync_category(SyncCategory::Attachments, files_only)
            .unwrap();
        receiver
            .set_device_sync_category(SyncCategory::History, !files_only)
            .unwrap();
        let contents = b"offline personal attachment with durable bytes";
        let path = dir.path().join("personal.bin");
        std::fs::write(&path, contents).unwrap();
        let (id, file) = source
            .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
            .await
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
        let server = tokio::spawn(source.clone().run_accept_loop(listener));
        for _ in 0..2 {
            let (_, _, version) = receiver
                .pull_account_history_page(&peer, None, [0; 32])
                .await
                .unwrap();
            assert_eq!(version, AccountSyncVersion::V2);
        }
        let history = receiver
            .account_history(&receiver.account_id(), 10)
            .unwrap();
        assert_eq!(
            history.len(),
            1,
            "repeated metadata import must deduplicate"
        );
        assert_eq!(history[0].id, id);
        assert!(history[0].file.is_some());
        assert!(
            !receiver.media.contains(file),
            "file card import alone must not copy bytes"
        );
        assert_eq!(receiver.file_progress(file).unwrap().unwrap().done, 0);
        if files_only {
            receiver
                .pull_account_attachment(&peer, file, AccountSyncVersion::V2)
                .await
                .unwrap();
            let saved = dir.path().join("received.bin");
            receiver.save_directory_archive(file, &saved).unwrap();
            assert_eq!(std::fs::read(saved).unwrap(), contents);
        }
        // An old decoder must never receive the personal proof extension.
        let (legacy, _, _) = source.export_sync_records(
            &receiver.identity.public(),
            None,
            true,
            true,
            AccountSyncVersion::V1,
        );
        assert!(
            !legacy
                .iter()
                .any(|record| matches!(record, HistoryRecord::FileCard(_)))
        );
        server.abort();
        let _ = server.await;
    }
}

#[tokio::test]
async fn account_sync_personal_file_proof_rejects_changed_digest_host_author_and_signature() {
    use crate::identity::device::DeviceIdentity;
    let (dir, source, receiver) = sibling_nodes();
    let path = dir.path().join("proof.bin");
    std::fs::write(&path, b"proof binding").unwrap();
    source
        .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let (records, _, _) = source.export_sync_records(
        &receiver.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    );
    let card = records
        .iter()
        .find_map(|record| {
            if let HistoryRecord::FileCard(card) = record {
                Some(card.clone())
            } else {
                None
            }
        })
        .unwrap();
    for defect in ["digest", "host", "author", "signature"] {
        let mut altered = card.clone();
        let mut payload: FileCardPayload = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .deserialize(&altered.payload)
            .unwrap();
        match defect {
            "host" => altered.host = [8; 32],
            "signature" => payload.proof.sig[0] ^= 1,
            _ => {
                let outsider = DeviceIdentity::generate();
                let signer = if defect == "author" {
                    &outsider
                } else {
                    &source.identity
                };
                let mut cipher = payload.proof.ciphertext.clone();
                if defect == "digest" {
                    cipher[6] ^= 1;
                }
                payload.proof = Event::new(
                    signer,
                    payload.proof.conversation_id,
                    payload.proof.seq,
                    payload.proof.parents.clone(),
                    payload.proof.lamport,
                    payload.proof.wall_clock,
                    crate::eventlog::EventKind::FileManifest,
                    cipher,
                );
                altered.event_id = *payload.proof.id.as_bytes();
                altered.from = payload.proof.author.user_id();
            }
        }
        altered.payload = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(&payload)
            .unwrap();
        assert!(
            receiver
                .import_account_file_card(&altered, AccountSyncVersion::V2)
                .is_err(),
            "accepted invalid {defect}"
        );
        assert!(
            receiver
                .account_history(&receiver.account_id(), 10)
                .unwrap()
                .is_empty()
        );
    }
    receiver
        .import_account_file_card(&card, AccountSyncVersion::V2)
        .unwrap();
    assert_eq!(
        receiver
            .account_history(&receiver.account_id(), 10)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn account_sync_attachment_selection_does_not_park_document_scheduler() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (_dir, source, receiver) = sibling_nodes();
    receiver
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    source
        .set_device_hostname(Some("before-selection"))
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let entered_tx = std::sync::Mutex::new(Some(entered_tx));
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = std::sync::Mutex::new(release_rx);
    let requested = Arc::new(AtomicBool::new(false));
    let refreshed = Arc::new(AtomicBool::new(false));
    let hook_requested = requested.clone();
    let hook_refreshed = refreshed.clone();
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, event| {
        if event == "attachment_selection_begin"
            && let Some(entered) = entered_tx.lock().unwrap().take()
        {
            entered.send(()).unwrap();
            release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .expect("release paused attachment selection");
        } else if event.starts_with("control_refresh") && hook_requested.load(Ordering::SeqCst) {
            hook_refreshed.store(true, Ordering::SeqCst);
        }
    }));
    let worker = tokio::spawn(receiver.clone().run_account_history_loop());
    tokio::time::timeout(Duration::from_secs(5), entered_rx)
        .await
        .unwrap()
        .unwrap();
    source
        .set_device_hostname(Some("during-selection"))
        .unwrap();
    requested.store(true, Ordering::SeqCst);
    // Model the changed source's authenticated hint while local selection is held.
    receiver.request_sibling_pull(&source.identity.public());
    let progressed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if refreshed.load(Ordering::SeqCst)
                && receiver
                    .device_hostnames()
                    .unwrap()
                    .get(&source.user_id())
                    .map(String::as_str)
                    == Some("during-selection")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    release_tx.send(()).unwrap();
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    receiver.runtime_work.close();
    tokio::time::timeout(Duration::from_secs(2), receiver.runtime_work.drain())
        .await
        .unwrap();
    assert!(
        progressed.is_ok(),
        "a local attachment scan parked the document scheduler despite its independent lanes"
    );
}

#[tokio::test]
async fn account_sync_attachment_preparation_releases_commit_guards_and_rechecks_changes() {
    for change in ["none", "policy", "delete", "retire"] {
        let (dir, source, receiver) = sibling_nodes();
        for node in [&source, &receiver] {
            node.set_device_sync_category(SyncCategory::Attachments, true)
                .unwrap();
        }
        let bytes = b"attachment preparation must not block unrelated local intent";
        let path = dir.path().join("prepared.bin");
        std::fs::write(&path, bytes).unwrap();
        let (id, file) = source
            .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
        let server = tokio::spawn(source.clone().run_accept_loop(listener));
        receiver
            .pull_account_history_page(&peer, None, [0; 32])
            .await
            .unwrap();
        assert!(!receiver.media.contains(file));
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = std::sync::Mutex::new(release_rx);
        receiver.media.before_prepare_for_test(Box::new(move || {
            entered_tx.send(()).unwrap();
            release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .expect("release paused attachment preparation");
        }));
        let receiving = receiver.clone();
        let pull = tokio::spawn(async move {
            receiving
                .pull_account_attachment(&peer, file, AccountSyncVersion::V2)
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), entered_rx)
            .await
            .unwrap()
            .unwrap();
        let free = (
            receiver.delivery.try_lock().is_ok(),
            receiver.account_sync_policy.try_lock().is_ok(),
            receiver.account_sync_commit.try_lock().is_ok(),
        );
        // Release first on failure: an async watchdog cannot cancel a blocked
        // filesystem worker, and the fixture must never strand one on panic.
        if free != (true, true, true) {
            release_tx.send(()).unwrap();
            let _ = pull.await;
            server.abort();
            let _ = server.await;
            panic!("bulk attachment preparation retained delivery/policy/commit guards: {free:?}");
        }
        assert!(!receiver.media.contains(file));
        match change {
            "policy" => {
                receiver
                    .set_device_sync_category(SyncCategory::Attachments, false)
                    .unwrap();
                receiver
                    .set_device_sync_category(SyncCategory::Attachments, true)
                    .unwrap();
            }
            "delete" => {
                let host = account_conversation_id(&receiver.account_id(), &receiver.account_id());
                receiver.delete_message(host, id, true).unwrap();
            }
            "retire" => {
                receiver.runtime_work.close();
                assert!(
                    tokio::time::timeout(Duration::from_millis(25), receiver.runtime_work.drain())
                        .await
                        .is_err(),
                    "retirement must retain the admitted preparation until its real work ends"
                );
            }
            _ => {
                assert!(receiver.device_sync_policy_snapshot().0.attachments);
                assert!(
                    receiver
                        .delivery
                        .lock()
                        .unwrap()
                        .pending_transactions()
                        .is_empty()
                );
            }
        }
        release_tx.send(()).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), pull)
            .await
            .unwrap()
            .unwrap();
        server.abort();
        let _ = server.await;
        if change == "none" {
            result.unwrap();
            assert_eq!(receiver.read_media(file).unwrap(), bytes);
        } else {
            assert!(
                result.is_err(),
                "{change} must revoke prepared attachment publication"
            );
            assert!(
                !receiver.media.contains(file),
                "{change} published stale bytes"
            );
        }
        receiver.runtime_work.close();
        tokio::time::timeout(Duration::from_secs(2), receiver.runtime_work.drain())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn account_sync_attachment_receiver_rejects_off_on_revision_before_commit() {
    use tokio::net::TcpListener;
    for scenario in ["aba", "clear", "interrupted"] {
        let (dir, source, receiver) = sibling_nodes();
        source
            .set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
        receiver
            .set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
        let bytes = b"stale attachment stream";
        let path = dir.path().join("stale.bin");
        std::fs::write(&path, bytes).unwrap();
        let (_, file) = source
            .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
            .await
            .unwrap();
        let (records, _, _) = source.export_sync_records(
            &receiver.identity.public(),
            None,
            true,
            true,
            AccountSyncVersion::V2,
        );
        receiver
            .apply_account_history_page(&records, AccountSyncVersion::V2)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
        let serving = source.clone();
        let changing = receiver.clone();
        let server = tokio::spawn(async move {
            let (mut channel, _, request) = accept_account_test_request(&listener, &serving).await;
            assert!(matches!(
                request,
                AccountHistoryFrame::AttachmentRequest { .. }
            ));
            let checksum: [u8; 32] = Sha256::digest(bytes).into();
            send_frame(
                &mut channel,
                AccountSyncVersion::V2,
                &AccountHistoryFrame::AttachmentStart {
                    file_conv: *file.as_bytes(),
                    name: "stale.bin".into(),
                    size: bytes.len() as u64,
                    sha256: checksum,
                },
            )
            .await
            .unwrap();
            send_frame(
                &mut channel,
                AccountSyncVersion::V2,
                &AccountHistoryFrame::AttachmentChunk {
                    bytes: bytes.to_vec(),
                },
            )
            .await
            .unwrap();
            match scenario {
                "aba" => {
                    changing
                        .set_device_sync_category(SyncCategory::Attachments, false)
                        .unwrap();
                    changing
                        .set_device_sync_category(SyncCategory::Attachments, true)
                        .unwrap();
                }
                "clear" => {
                    changing
                        .clear_account_conversation(&changing.account_id())
                        .unwrap();
                }
                _ => return,
            }
            send_frame(
                &mut channel,
                AccountSyncVersion::V2,
                &AccountHistoryFrame::AttachmentComplete,
            )
            .await
            .unwrap();
        });
        assert!(
            receiver
                .pull_account_attachment(&peer, file, AccountSyncVersion::V2)
                .await
                .is_err()
        );
        assert!(!receiver.media.contains(file));
        server.await.unwrap();
        if scenario == "clear" {
            receiver
                .apply_account_history_page(&records, AccountSyncVersion::V2)
                .unwrap();
            assert!(
                receiver
                    .account_history(&receiver.account_id(), 10)
                    .unwrap()
                    .is_empty(),
                "backfill must not resurrect a cleared card"
            );
        }
    }
}

#[tokio::test]
async fn account_sync_stale_source_revision_never_sends_header_chunk_or_complete() {
    use tokio::net::TcpListener;
    let (_dir, source, receiver) = sibling_nodes();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = source.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut channel = serving.privacy_accept(stream).await.unwrap();
        let revision = serving.device_sync_policy_snapshot().1;
        serving
            .set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        serving
            .set_device_sync_category(SyncCategory::History, true)
            .unwrap();
        for frame in [
            AccountHistoryFrame::RecordHeader {
                conversation: [1; 32],
                from: "a".repeat(32),
                wall_clock: 1,
                event_id: [2; 32],
                total_len: 1,
            },
            AccountHistoryFrame::RecordChunk { bytes: vec![1] },
            AccountHistoryFrame::Complete {
                next_cursor: None,
                digest: [0; 32],
            },
            AccountHistoryFrame::AttachmentComplete,
        ] {
            assert!(
                serving
                    .send_account_frame(&mut channel, AccountSyncVersion::V2, revision, &frame)
                    .await
                    .is_err()
            );
        }
    });
    let mut channel = receiver
        .privacy_dial(address, &source.identity.public())
        .await
        .unwrap();
    assert!(channel.recv().await.is_err());
    server.await.unwrap();
}

#[tokio::test]
async fn account_sync_history_revision_changes_only_after_new_durable_import() {
    let (_dir, source, receiver) = sibling_nodes();
    source
        .enqueue_to_account(&source.account_id(), b"visible durable import", None)
        .await
        .unwrap();
    let (records, _, _) = source.export_sync_records(
        &receiver.identity.public(),
        None,
        true,
        false,
        AccountSyncVersion::V2,
    );
    let initial = receiver.account_history_revision();
    receiver
        .received
        .lock()
        .unwrap()
        .fail_appends_for_test(true)
        .unwrap();
    assert!(
        receiver
            .apply_account_history_page(&records, AccountSyncVersion::V2)
            .is_err()
    );
    assert_eq!(receiver.account_history_revision(), initial);
    receiver
        .received
        .lock()
        .unwrap()
        .fail_appends_for_test(false)
        .unwrap();
    receiver
        .apply_account_history_page(&records, AccountSyncVersion::V2)
        .unwrap();
    let imported = receiver.account_history_revision();
    assert_ne!(
        imported, initial,
        "new durable history must invalidate the UI projection"
    );
    receiver
        .apply_account_history_page(&records, AccountSyncVersion::V2)
        .unwrap();
    assert_eq!(
        receiver.account_history_revision(),
        imported,
        "duplicate imports must not cause repeated UI reloads"
    );
}

#[tokio::test]
async fn account_sync_third_sibling_uses_durable_copy_after_original_goes_offline() {
    use tokio::net::TcpListener;
    let (dir, source, middle) = sibling_nodes();
    source
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    middle
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    let bytes = b"verified sibling copy remains available independently";
    let path = dir.path().join("three.bin");
    std::fs::write(&path, bytes).unwrap();
    let (id, file) = source
        .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    std::fs::remove_file(path).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&middle, &source, listener.local_addr().unwrap());
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    middle
        .pull_account_history_page(&peer, None, [0; 32])
        .await
        .unwrap();
    middle
        .pull_account_attachment(&peer, file, AccountSyncVersion::V2)
        .await
        .unwrap();
    server.abort();
    let _ = server.await;
    let third = open_sibling(&dir.path().join("third"), &source.account);
    for (owner, other) in [(&middle, &third), (&third, &middle)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(super::super::account_devices::AccountDevice {
                public: other.identity.public(),
                certificate: owner.account.certify(&other.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&third, &middle, listener.local_addr().unwrap());
    let server = tokio::spawn(middle.clone().run_accept_loop(listener));
    for _ in 0..2 {
        third
            .pull_account_history_page(&peer, None, [0; 32])
            .await
            .unwrap();
    }
    let history = third.account_history(&third.account_id(), 10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, id);
    assert!(!third.media.contains(file));
    third
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    third
        .pull_account_attachment(&peer, file, AccountSyncVersion::V2)
        .await
        .unwrap();
    let output = dir.path().join("third-output.bin");
    third.save_directory_archive(file, &output).unwrap();
    assert_eq!(std::fs::read(output).unwrap(), bytes);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn account_sync_legacy_sibling_file_offer_cannot_bypass_bytes_off() {
    let (dir, source, receiver) = sibling_nodes();
    let address = "127.0.0.1:9".parse().unwrap();
    sibling_peer(&source, &receiver, address);
    sibling_peer(&receiver, &source, address);
    let path = dir.path().join("legacy.bin");
    std::fs::write(&path, b"legacy sibling bytes").unwrap();
    let (id, file) = source
        .enqueue_file_dm(&receiver.user_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let event = source
        .delivery
        .lock()
        .unwrap()
        .message(id)
        .unwrap()
        .destinations[0]
        .event
        .clone();
    // Reconstruct a manifest accepted by an older build, before category controls.
    let plain = crate::dm::open(
        &receiver.identity,
        &source.identity.public().x25519_pub,
        &event.ciphertext,
    )
    .unwrap();
    super::super::files::validated_manifest(&plain).unwrap();
    receiver
        .log
        .lock()
        .unwrap()
        .append_durable(event.clone())
        .unwrap();
    let row = super::super::received_log::ReceivedEntry {
        event_id: event.id,
        conversation: event.conversation_id,
        from: event.author.user_id(),
        wall_clock: event.wall_clock,
        plaintext: plain,
    };
    receiver
        .received_files
        .lock()
        .unwrap()
        .record_file_with_reception(&row, Some(&event), None)
        .unwrap();
    assert_eq!(
        receiver
            .attachment_consent_for_peer(file, id, &source.identity.public())
            .unwrap(),
        super::super::attachment_consent::ReceiveDecision::Pending
    );
    assert!(
        !receiver
            .attachment_chunk_author_allowed(file, &source.identity.public().ed25519_pub)
            .unwrap()
    );
    receiver
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    assert_eq!(
        receiver
            .attachment_consent_for_peer(file, id, &source.identity.public())
            .unwrap(),
        super::super::attachment_consent::ReceiveDecision::Accepted
    );
    assert!(
        receiver
            .attachment_chunk_author_allowed(file, &source.identity.public().ed25519_pub)
            .unwrap()
    );
}

#[tokio::test]
async fn account_sync_legacy_sibling_raw_file_export_respects_attachment_category() {
    use crate::eventlog::sync::SyncStore;
    let (dir, source, receiver) = sibling_nodes();
    sibling_peer(&source, &receiver, "127.0.0.1:9".parse().unwrap());
    let path = dir.path().join("raw-legacy.bin");
    std::fs::write(&path, b"raw legacy sibling bytes").unwrap();
    let (id, _) = source
        .enqueue_file_dm(&receiver.user_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let event = source
        .delivery
        .lock()
        .unwrap()
        .message(id)
        .unwrap()
        .destinations[0]
        .event
        .clone();
    let store = source.serve_sync_store(&receiver.identity.public());
    let visible = || {
        store
            .lock()
            .unwrap()
            .events_excluding(&event.conversation_id, &HashSet::new())
            .unwrap()
    };
    assert!(
        visible().is_empty(),
        "raw legacy file metadata must not bypass bytes-off; V2 metadata has its own negotiated path"
    );
    source
        .set_device_sync_category(SyncCategory::History, false)
        .unwrap();
    source
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    assert!(visible().iter().any(|row| row.id == event.id));
}

#[tokio::test]
async fn account_sync_sibling_profile_remains_live_when_history_ancestor_is_paused() {
    use tokio::net::TcpListener;
    let (_dir, source, receiver) = sibling_nodes();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&source, &receiver, listener.local_addr().unwrap());
    sibling_peer(&receiver, &source, "127.0.0.1:9".parse().unwrap());
    source
        .enqueue_to_account(&source.account_id(), b"paused ancestor", None)
        .await
        .unwrap();
    source
        .set_device_sync_category(SyncCategory::History, false)
        .unwrap();
    receiver
        .set_device_sync_category(SyncCategory::History, false)
        .unwrap();
    let avatar = b"data:image/png;base64,QQ==".to_vec();
    let payload =
        super::super::profile::ProfilePayload::new(&source.account, Some(avatar.clone()), 42);
    let conv = super::super::conversation::dm_conversation_id(
        &source.identity.public(),
        &receiver.identity.public(),
    );
    let sealed = crate::dm::seal(
        &source.identity,
        &receiver.identity.public().x25519_pub,
        &payload.encode(),
    )
    .unwrap();
    source
        .append_event(conv, crate::eventlog::EventKind::Profile, sealed)
        .unwrap();
    let profile = source
        .log
        .lock()
        .unwrap()
        .events(&conv)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == crate::eventlog::EventKind::Profile)
        .unwrap()
        .clone();
    assert!(
        profile.parents.is_empty(),
        "sibling profile leaves must not depend on paused content"
    );
    let server = tokio::spawn(receiver.clone().run_accept_loop(listener));
    source.deliver_direct(&peer, conv).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while receiver
            .peer_avatar(&receiver.account_id())
            .unwrap()
            .as_ref()
            != Some(&avatar)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        receiver
            .account_history(&receiver.account_id(), 10)
            .unwrap()
            .is_empty()
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn account_sync_restart_replays_retained_sibling_cipher_without_discovery() {
    use crate::{discovery::Roster, identity::device::DeviceIdentity};
    use std::sync::Mutex;
    use tokio::sync::mpsc;
    let (dir, source, receiver) = sibling_nodes();
    sibling_peer(&source, &receiver, "127.0.0.1:9".parse().unwrap());
    sibling_peer(&receiver, &source, "127.0.0.1:9".parse().unwrap());
    let profile = dir.path().join("receiver");
    receiver
        .configure_privacy(
            &profile,
            "pw",
            &receiver.signed_announce("receiver", 9),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
    let identity = receiver.identity.secret_bytes();
    let account = receiver.account.secret_bytes();
    receiver
        .set_device_sync_category(SyncCategory::History, false)
        .unwrap();
    let id = source
        .enqueue_to_account(
            &source.account_id(),
            b"retained across receiver restart",
            None,
        )
        .await
        .unwrap();
    let event = source
        .delivery
        .lock()
        .unwrap()
        .message(id)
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
    receiver.emit_new_messages(event.conversation_id);
    assert!(
        receiver
            .account_history(&receiver.account_id(), 10)
            .unwrap()
            .is_empty()
    );
    drop(receiver);
    let (dm, _) = mpsc::unbounded_channel();
    let (channel, _) = mpsc::unbounded_channel();
    let (file, _) = mpsc::unbounded_channel();
    let receiver = Node::open_with_account(
        DeviceIdentity::from_secret_bytes(identity.0, identity.1),
        Account::from_secret_bytes(account),
        Arc::new(Mutex::new(Roster::default())),
        dm,
        channel,
        file,
        &profile.join("events.log"),
        &profile.join("sent.log"),
        "pw",
    )
    .unwrap();
    receiver
        .configure_privacy(
            &profile,
            "pw",
            &receiver.signed_announce("receiver", 9),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
    assert!(
        receiver
            .routing_peers()
            .iter()
            .all(|peer| !peer.has_lan_route())
    );
    receiver
        .set_device_sync_category(SyncCategory::History, true)
        .unwrap();
    assert_eq!(
        receiver
            .account_history(&receiver.account_id(), 10)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn account_sync_pending_channel_requester_receives_no_archive_or_file_bytes() {
    use tokio::net::TcpListener;
    let (dir, source, receiver) = sibling_nodes();
    source
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    sibling_peer(&source, &receiver, "127.0.0.1:9".parse().unwrap());
    // The owner belongs to another account. Retain genuine content from this
    // account's earlier accepted lifetime, then remove and re-invite its only
    // physical source. The receiver's account is therefore actually pending.
    let owner = open_sibling(&dir.path().join("external-owner"), &Account::generate());
    assert_ne!(owner.account_id(), source.account_id());
    let group = owner
        .create_channel_invited("private", vec![source.identity.public()])
        .await
        .unwrap();
    let copy_public = |from: &Node, to: &Node| {
        let events: Vec<_> = from
            .log
            .lock()
            .unwrap()
            .events(&group)
            .unwrap()
            .into_iter()
            .collect();
        let mut log = to.log.lock().unwrap();
        for event in events {
            if log.get(&event.id).unwrap().is_none() {
                log.append(event).unwrap();
            }
        }
        drop(log);
        to.process_channel(group);
        crate::node::test_support::settle_group_metadata(to, group);
    };
    copy_public(&owner, &source);
    source.accept_channel_invite(group).await.unwrap();
    copy_public(&source, &owner);
    source
        .send_channel_message(group, b"accepted members only")
        .await
        .unwrap();
    let path = dir.path().join("private.txt");
    std::fs::write(&path, b"private file bytes").unwrap();
    let file = source
        .send_file_channel(group, &path, crate::file::FileKind::File)
        .await
        .unwrap();
    source
        .save_directory_archive(file, &dir.path().join("retained.txt"))
        .unwrap();
    copy_public(&source, &owner);
    owner
        .remove_channel_member(group, &source.user_id())
        .await
        .unwrap();
    copy_public(&owner, &source);
    owner
        .add_channel_member(group, source.identity.public())
        .await
        .unwrap();
    copy_public(&owner, &source);
    assert!(
        source
            .channels
            .lock()
            .unwrap()
            .state(&group)
            .unwrap()
            .pending_invite()
    );
    assert!(
        !source
            .account_group_projection(group)
            .unwrap()
            .state
            .unwrap()
            .is_accepted_member(&source.user_id())
    );
    assert!(receiver.channel_members(group).is_empty());
    // Exclude background channel recovery while this fixture owns the real
    // pending-account transition. Authentication and serving use production paths.
    let serving = source.clone();
    let mut server = tokio::task::JoinSet::new();
    server.spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = accepted.unwrap();
                    let serving = serving.clone();
                    connections.spawn(async move {
                        let channel = serving.privacy_accept(stream).await.unwrap();
                        serving.serve_connection(channel).await;
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    });
    for accepted in [false, true] {
        if accepted {
            source.accept_channel_invite(group).await.unwrap();
            copy_public(&source, &owner);
            assert!(
                source
                    .account_group_projection(group)
                    .unwrap()
                    .state
                    .unwrap()
                    .is_accepted_member(&source.user_id())
            );
        }
        let mut io = receiver
            .privacy_dial(peer.addr, &peer.public)
            .await
            .unwrap();
        send_frame(
            &mut io,
            AccountSyncVersion::V2,
            &AccountHistoryFrame::Request {
                version: 2,
                account_id: source.account_id(),
                cursor: None,
                known_digest: [0; 32],
                wanted: DeviceSyncPolicy {
                    attachments: true,
                    ..DeviceSyncPolicy::default()
                },
            },
        )
        .await
        .unwrap();
        let mut saw_channel = false;
        let mut saw_file = false;
        loop {
            let bytes = tokio::time::timeout(Duration::from_secs(3), io.recv())
                .await
                .unwrap()
                .unwrap();
            match AccountHistoryFrame::decode_versioned(&bytes).unwrap().1 {
                AccountHistoryFrame::ChannelHeader { .. } => saw_channel = true,
                AccountHistoryFrame::FileCardHeader { .. } => saw_file = true,
                AccountHistoryFrame::Complete { .. } => break,
                _ => {}
            }
        }
        assert_eq!(
            saw_channel, accepted,
            "pending invitation must not disclose channel plaintext"
        );
        assert_eq!(
            saw_file, accepted,
            "pending invitation must not disclose file cards"
        );
        assert_eq!(
            source
                .attachment_for_sibling(file, &receiver.identity.public())
                .unwrap()
                .is_some(),
            accepted,
            "attachment serving requires a currently accepted source in the requesting account"
        );
        let mut attachment = receiver
            .begin_account_exchange(
                &peer,
                AccountSyncVersion::V2,
                AccountHistoryFrame::AttachmentRequestChecked {
                    account_id: source.account_id(),
                    file_conv: *file.as_bytes(),
                },
            )
            .await
            .unwrap();
        let mut copied = Vec::new();
        let mut started = false;
        loop {
            let bytes = tokio::time::timeout(Duration::from_secs(3), attachment.recv())
                .await
                .unwrap()
                .unwrap();
            match AccountHistoryFrame::decode_versioned(&bytes).unwrap().1 {
                AccountHistoryFrame::AttachmentUnavailable { .. } => {
                    assert!(!accepted);
                    break;
                }
                AccountHistoryFrame::AttachmentStart { .. } => {
                    assert!(
                        accepted,
                        "a pending account must receive no attachment header"
                    );
                    started = true;
                }
                AccountHistoryFrame::AttachmentChunk { bytes } => {
                    assert!(
                        accepted,
                        "a pending account must receive no attachment chunks"
                    );
                    copied.extend(bytes);
                }
                AccountHistoryFrame::AttachmentComplete => {
                    assert!(accepted);
                    break;
                }
                frame => panic!("unexpected attachment response: {frame:?}"),
            }
        }
        assert_eq!(started, accepted);
        assert_eq!(
            copied,
            if accepted {
                b"private file bytes".to_vec()
            } else {
                Vec::new()
            }
        );
        attachment.recycle(&receiver);
    }
    server.abort_all();
    while server.join_next().await.is_some() {}
}

#[test]
fn pairing_export_stops_at_record_budget_before_building_the_remaining_archive() {
    let (_dir, source, _) = sibling_nodes();
    let own = source.account_id();
    let conv = account_conversation_id(&own, &own);
    let mut sent = source.sentlog.lock().unwrap();
    for index in 0..4100u64 {
        let mut id = [0; 32];
        id[..8].copy_from_slice(&index.to_be_bytes());
        let wire = DmEnvelope::new(own.clone(), own.clone(), id, b"bounded".to_vec()).encode();
        sent.record(conv, index, index, &wire).unwrap();
    }
    drop(sent);
    assert_eq!(source.export_account_backfill().unwrap().len(), 4096);
}

#[tokio::test]
async fn account_history_worker_drains_continuation_without_waiting_retry_interval() {
    use crate::transport::diagnostics;
    use tokio::net::TcpListener;
    let (_dir, source, receiver) = sibling_nodes();
    for index in 0..40 {
        source
            .enqueue_to_account(
                &source.account_id(),
                format!("history-{index}").as_bytes(),
                None,
            )
            .await
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    #[derive(Default)]
    struct ContinuationTiming {
        completed_page: Option<std::time::Instant>,
        longest_gap: Duration,
        continued_requests: usize,
    }
    let continuation = Arc::new(std::sync::Mutex::new(ContinuationTiming::default()));
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let expected = source.identity.public();
        let continuation = continuation.clone();
        move |public, phase| {
            if public != expected {
                return;
            }
            let mut timing = continuation.lock().unwrap();
            if phase == "history_end outcome=ok" {
                // The complete page has passed authenticated transport and
                // durable import. Cold startup and its writes precede this.
                timing.completed_page = Some(std::time::Instant::now());
            } else if phase.starts_with("history_begin ") {
                // Include a reset cursor: periodic repair must not hide lost
                // continuation state by beginning a new comparison instead.
                if let Some(completed) = timing.completed_page.take() {
                    timing.longest_gap = timing.longest_gap.max(completed.elapsed());
                }
                if phase == "history_begin after=true" {
                    timing.continued_requests += 1;
                }
            }
        }
    }));
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    // Replace only the original startup tick with one retained initial demand.
    // Disable periodic repair so it cannot rescue a lost continuation even if
    // the cold first page finishes just before the next ten-second tick.
    // Run the explicit sample alone because the app counters are process-wide.
    let observation =
        std::env::var_os("MESH_MEASURE_ACCOUNT_CATCH_UP").map(|_| diagnostics::begin());
    let started = std::time::Instant::now();
    receiver.account_sync_notify.notify_one();
    let worker = tokio::spawn(receiver.clone().run_account_history_loop_with_tick(None));
    // Bound the complete real transfer separately from every continuation gap.
    // No subsequent synthetic wake or explicit preparation turn is injected.
    let outcome = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(ticket) = observation {
                assert!(diagnostics::sample(ticket).is_some());
            }
            if receiver
                .account_history(&receiver.account_id(), 100)
                .unwrap()
                .len()
                == 40
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let elapsed = started.elapsed();
    let transport = observation.map(|ticket| {
        let snapshot = diagnostics::sample(ticket);
        diagnostics::stop(ticket);
        snapshot.expect("isolated catch-up observation must stay active")
    });
    *receiver.account_client_test_hook.lock().unwrap() = None;
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    outcome.expect("all forty real history messages must finish within the fixture bound");
    let timing = continuation.lock().unwrap();
    if let Some(transport) = transport {
        assert!(transport.sent_frame_bytes > 0);
        assert!(transport.received_frame_bytes > 0);
        eprintln!(
            "catch_up messages=40 elapsed_ms={} encrypted_frame_bytes={} continuations={} longest_gap_ms={}",
            elapsed.as_millis(),
            transport.sent_frame_bytes,
            timing.continued_requests,
            timing.longest_gap.as_millis()
        );
    }
    assert!(
        timing.continued_requests > 0,
        "a completed page must dispatch its retained continuation"
    );
    assert!(
        timing.longest_gap < Duration::from_secs(3),
        "every follow-up must resume within three seconds, without the ten-second periodic retry"
    );
}

#[tokio::test]
async fn account_history_capacity_backoff_retains_demand_without_periodic_repair() {
    use futures_util::FutureExt;
    use tokio::net::TcpListener;

    let (_dir, source, receiver) = sibling_nodes();
    let original = source
        .enqueue_to_account(&source.account_id(), b"after admission recovers", None)
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let peer = sibling_peer(&receiver, &source, address);
    // Hold the real authentication owner: the worker must report local
    // backpressure before any history request reaches the source.
    let admission = receiver
        .sessions
        .authentication_admission(receiver.peer_endpoint_key(address, &peer.public))
        .await
        .unwrap();
    let attempts = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (busy_tx, busy_rx) = tokio::sync::oneshot::channel();
    let busy_tx = Arc::new(std::sync::Mutex::new(Some(busy_tx)));
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let expected = peer.public;
        let attempts = attempts.clone();
        move |public, phase| {
            if public != expected {
                return;
            }
            if phase.starts_with("history_begin ") {
                attempts.lock().unwrap().push(std::time::Instant::now());
            }
            if phase == "history_end outcome=capacity_busy"
                && let Some(tx) = busy_tx.lock().unwrap().take()
            {
                let _ = tx.send(std::time::Instant::now());
            }
        }
    }));
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn({
        let source = source.clone();
        async move {
            loop {
                let (mut io, version, frame) =
                    accept_account_test_request(&listener, &source).await;
                match frame {
                    AccountHistoryFrame::Request {
                        account_id,
                        cursor,
                        known_digest,
                        wanted,
                        ..
                    } => {
                        assert!(
                            source
                                .serve_account_history(
                                    &mut io,
                                    version,
                                    &account_id,
                                    cursor,
                                    known_digest,
                                    wanted,
                                )
                                .await
                        );
                    }
                    // Neither optional domain can import content or emit a
                    // fresh data-change wake that rescues the lost retry.
                    AccountHistoryFrame::FavoritesRequest { .. }
                    | AccountHistoryFrame::DocumentsRequest { .. } => {}
                    _ => panic!("unexpected request in admission-retry fixture"),
                }
            }
        }
    });
    let _ = receiver.account_sync_notify.notified().now_or_never();
    receiver.account_sync_notify.notify_one();
    tasks.spawn(receiver.clone().run_account_history_loop_with_tick(None));

    let busy_at = tokio::time::timeout(Duration::from_secs(10), busy_rx)
        .await
        .expect("held authentication must reach local history backpressure")
        .unwrap();
    assert!(
        receiver
            .account_history(&receiver.account_id(), 10)
            .unwrap()
            .is_empty()
    );
    drop(admission);
    // Releasing capacity does not publish data or notify the history scheduler.
    // Retained demand must respect the existing five-second backoff, then run
    // without a periodic tick or another account publication.
    tokio::time::sleep(Duration::from_millis(250)).await;
    let early_attempts = attempts.lock().unwrap().len();
    let recovered = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if receiver
                .account_history(&receiver.account_id(), 10)
                .unwrap()
                .iter()
                .any(|entry| entry.id == original && entry.text == b"after admission recovers")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    *receiver.account_client_test_hook.lock().unwrap() = None;
    tasks.abort_all();
    while let Some(result) = tasks.join_next().await {
        if let Err(error) = result {
            assert!(error.is_cancelled(), "fixture worker failed: {error}");
        }
    }
    assert_eq!(early_attempts, 1, "local capacity retry must not spin");
    recovered
        .expect("admitted history must retry after backoff without a fresh wake or repair tick");
    let attempts = attempts.lock().unwrap();
    assert!(attempts.len() >= 2);
    assert!(
        attempts[1].duration_since(busy_at) >= Duration::from_secs(5),
        "retained demand must not bypass its local-admission backoff"
    );
}

#[tokio::test]
async fn fresh_preferences_survive_an_invalidated_history_export() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (_dir, source, receiver) = sibling_nodes();
    for node in [&source, &receiver] {
        node.set_device_sync_category(SyncCategory::Appearance, true)
            .unwrap();
    }
    let theme = source
        .set_account_preference(
            SyncCategory::Appearance,
            "theme".into(),
            Some("light".into()),
        )
        .unwrap();
    source
        .set_device_sync_category(SyncCategory::Contacts, true)
        .unwrap();
    source
        .set_account_preference(SyncCategory::Contacts, "hidden".into(), Some("true".into()))
        .unwrap();
    let own = source.account_id();
    let conversation = account_conversation_id(&own, &own);
    let erased = source
        .enqueue_to_account(&own, b"erase before export", None)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let exchange = async || {
        let serve = async {
            let (mut io, version, request) = accept_account_test_request(&listener, &source).await;
            let AccountHistoryFrame::Request {
                account_id,
                cursor,
                known_digest,
                wanted,
                ..
            } = request
            else {
                panic!("expected a history request");
            };
            assert!(cursor.is_none() && known_digest == [0; 32]);
            assert!(wanted.history && wanted.appearance && !wanted.contacts);
            source
                .serve_account_history(&mut io, version, &account_id, cursor, known_digest, wanted)
                .await
        };
        tokio::join!(
            receiver.pull_account_history_page(&peer, None, [0; 32]),
            serve
        )
    };

    // Invalidate the actual index between its first snapshot and revalidation.
    // No timing assumption about concurrent deletion or the next retry is needed.
    let snapshots = Arc::new(AtomicUsize::new(0));
    *source.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let snapshots = snapshots.clone();
        let source = Arc::downgrade(&source);
        move |_, phase| {
            if phase == "archive_policy_snapshot_begin"
                && snapshots.fetch_add(1, Ordering::Relaxed) == 1
            {
                source
                    .upgrade()
                    .unwrap()
                    .account_suppression
                    .lock()
                    .unwrap()
                    .suppress(conversation, erased)
                    .unwrap();
            }
        }
    }));
    let (interrupted, served) = tokio::time::timeout(Duration::from_secs(10), exchange())
        .await
        .unwrap();
    *source.account_client_test_hook.lock().unwrap() = None;
    assert_eq!(snapshots.load(Ordering::Relaxed), 2);
    assert!(
        !served
            && matches!(
                interrupted,
                Err(NodeError::Session(SessionError::Transport(_)))
            )
    );
    assert!(receiver.account_history(&own, 10).unwrap().is_empty());
    assert!(
        receiver
            .account_preferences(SyncCategory::Contacts)
            .is_empty()
    );
    assert!(
        receiver.account_preferences(SyncCategory::Appearance) == [theme],
        "authorized preferences must arrive before the interrupted archive retries"
    );

    let (retried, served) = tokio::time::timeout(Duration::from_secs(10), exchange())
        .await
        .unwrap();
    assert!(served && retried.unwrap().0.is_none());
    assert!(receiver.account_history(&own, 10).unwrap().is_empty());
}

#[tokio::test]
async fn preference_only_history_reclaims_one_peer_slot_before_writing() {
    let (_dir, source, receiver) = sibling_nodes();
    for node in [&source, &receiver] {
        node.set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        node.set_device_sync_category(SyncCategory::Appearance, true)
            .unwrap();
    }
    source
        .set_account_preference(
            SyncCategory::Appearance,
            "theme".into(),
            Some("dark".into()),
        )
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let mut occupied: Vec<_> = (0..4)
        .map(|_| receiver.sessions.peer_socket(&peer.public, false).unwrap())
        .collect();
    let before = receiver.sessions.test_capacity_snapshot();
    let waiting = Arc::new(tokio::sync::Notify::new());
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let waiting = waiting.clone();
        let expected = peer.public.clone();
        move |public, phase| {
            if public == expected && phase == "preference_peer_capacity" {
                waiting.notify_one();
            }
        }
    }));
    tokio::time::timeout(Duration::from_secs(5), async {
        let pull = receiver.pull_account_history_page(&peer, None, [0; 32]);
        tokio::pin!(pull);
        tokio::select! {
            biased;
            _ = &mut pull => panic!("the preference pull finished before the peer released a slot"),
            _ = waiting.notified() => {}
        }
        assert_eq!(receiver.sessions.test_capacity_snapshot(), before);
        drop(occupied.pop());
        let serve = async {
            let (mut io, version, request) = accept_account_test_request(&listener, &source).await;
            let AccountHistoryFrame::Request {
                account_id,
                cursor,
                known_digest,
                wanted,
                ..
            } = request
            else {
                panic!("expected one preference pull");
            };
            assert!(
                wanted.appearance && !wanted.history && !wanted.attachments && !wanted.contacts
            );
            assert!(
                source
                    .serve_account_history(
                        &mut io,
                        version,
                        &account_id,
                        cursor,
                        known_digest,
                        wanted
                    )
                    .await
            );
        };
        let (result, ()) = tokio::join!(pull, serve);
        result.unwrap();
    })
    .await
    .expect("preference admission must stay inside the original exchange budget");
    assert!(
        receiver
            .account_preferences(SyncCategory::Appearance)
            .iter()
            .any(|record| record.value.as_deref() == Some("dark"))
    );
}

#[tokio::test(start_paused = true)]
async fn preference_only_history_bounds_pressure_without_delaying_bulk_denial() {
    let (_dir, source, receiver) = sibling_nodes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let _occupied: Vec<_> = (0..4)
        .map(|_| receiver.sessions.peer_socket(&peer.public, false).unwrap())
        .collect();
    let before = receiver.sessions.test_capacity_snapshot();
    receiver
        .set_device_sync_category(SyncCategory::Appearance, true)
        .unwrap();
    for history in [true, false] {
        receiver
            .set_device_sync_category(SyncCategory::History, history)
            .unwrap();
        let start = tokio::time::Instant::now();
        let result = receiver
            .pull_account_history_page(&peer, None, [0; 32])
            .await;
        assert!(result.as_ref().is_err_and(local_sync_capacity_busy));
        if history {
            assert_eq!(start.elapsed(), Duration::ZERO);
        } else {
            assert!((Duration::from_secs(2)..Duration::from_secs(3)).contains(&start.elapsed()));
        }
        assert_eq!(receiver.sessions.test_capacity_snapshot(), before);
    }
}

#[test]
fn preference_only_admission_has_one_short_retry_until_progress() {
    let mut cursor = PeerCursor::default();
    let mut policy = DeviceSyncPolicy {
        history: false,
        appearance: true,
        ..DeviceSyncPolicy::default()
    };
    let short = Duration::from_millis(500);
    let normal = Duration::from_secs(5);
    assert_eq!(cursor.history_admission_delay(policy), short);
    for _ in 0..3 {
        assert_eq!(cursor.history_admission_delay(policy), normal);
    }
    assert_eq!(cursor.history_failures, 0);
    assert!(cursor.complete_page(None, [1; 32]));
    policy.history = true;
    assert_eq!(cursor.history_admission_delay(policy), normal);
    policy.history = false;
    policy.appearance = false;
    assert_eq!(cursor.history_admission_delay(policy), normal);
    policy.appearance = true;
    assert_eq!(cursor.history_admission_delay(policy), short);
}

#[test]
fn growing_archive_continuation_keeps_progress_without_claiming_up_to_date() {
    let mut state = PeerCursor::default();
    assert!(!state.complete_page(
        Some(HistoryCursor {
            tag: 0,
            id: [1; 32]
        }),
        [1; 32]
    ));
    assert!(!state.complete_page(
        Some(HistoryCursor {
            tag: 0,
            id: [2; 32]
        }),
        [2; 32]
    ));
    assert_eq!(state.next.unwrap().id, [2; 32]);
    // Finishing a changed sweep schedules a fresh sweep to recover lower new IDs.
    assert!(!state.complete_page(None, [3; 32]));
    assert!(state.next.is_none());
    assert_eq!(state.known_digest, [0; 32]);
    assert!(state.complete_page(None, [3; 32]));
}

#[tokio::test]
async fn phone_history_unchanged_digest_skips_page_selection_but_not_continuations() {
    let (_dir, source, receiver) = sibling_nodes();
    let peer = receiver.identity.public();
    for n in 0..=RECORDS_PER_PAGE {
        source
            .enqueue_to_account(&source.account_id(), format!("text-{n}").as_bytes(), None)
            .await
            .unwrap();
    }
    let select = |cursor, preferences: &[AccountPreference], known| {
        source
            .prepare_account_page(
                &peer,
                cursor,
                true,
                false,
                AccountSyncVersion::V2,
                Some((preferences, known)),
            )
            .unwrap()
    };
    let (records, next, known, _) = select(None, &[], [0; 32]);
    assert_eq!(records.len(), RECORDS_PER_PAGE);
    assert!(next.is_some());
    let selections = || source.account_archive_cache.lock().unwrap().page_selections;
    let before = selections();
    for _ in 0..100 {
        let (rows, cursor, digest, _) = select(None, &[], known);
        assert!(rows.is_empty() && cursor.is_none());
        assert_eq!(digest, known);
    }
    assert_eq!(selections(), before);
    assert_eq!(select(next, &[], known).0.len(), 1);
    let preference = AccountPreference {
        category: SyncCategory::Appearance,
        key: "theme".into(),
        value: Some("dark".into()),
        revision: 1,
        device_id: source.user_id(),
    };
    let (rows, _, changed, _) = select(None, &[preference], known);
    assert_ne!(changed, known);
    assert_eq!(rows.len(), RECORDS_PER_PAGE);
    source
        .enqueue_to_account(&source.account_id(), b"more", None)
        .await
        .unwrap();
    assert_ne!(select(None, &[], known).2, known);
    source
        .sentlog
        .lock()
        .unwrap()
        .remove_where(|_| true)
        .unwrap();
    let (rows, _, empty, _) = select(None, &[], known);
    assert_ne!(empty, known);
    assert!(rows.is_empty());
}

#[tokio::test]
async fn archive_selectors_reuse_pages_and_scan_only_appends_but_invalidate_erasure() {
    let (_dir, source, receiver) = sibling_nodes();
    for index in 0..40 {
        source
            .enqueue_to_account(
                &source.account_id(),
                format!("row-{index}").as_bytes(),
                None,
            )
            .await
            .unwrap();
    }
    let public = receiver.identity.public();
    let (_, next, _) =
        source.export_sync_records(&public, None, true, false, AccountSyncVersion::V2);
    assert!(next.is_some(), "fixture must resume a multi-page archive");
    let scanned = source.account_archive_cache.lock().unwrap().scanned_rows;
    source.export_sync_records(&public, next, true, false, AccountSyncVersion::V2);
    {
        let cache = source.account_archive_cache.lock().unwrap();
        assert_eq!(cache.builds, 1, "another page uses the same metadata index");
        assert_eq!(
            (cache.page_fullscan_steps, cache.page_source_checks),
            (0, 1),
            "archive continuation rescanned its prefix or repeated a conversation source check"
        );
        assert_eq!(cache.scanned_rows, scanned);
    }
    source
        .enqueue_to_account(&source.account_id(), b"one append", None)
        .await
        .unwrap();
    source.export_sync_records(&public, None, true, false, AccountSyncVersion::V2);
    let appended = source.account_archive_cache.lock().unwrap().scanned_rows;
    assert!(
        appended <= scanned + 2,
        "appending must not decode the retained archive again"
    );
    source
        .sentlog
        .lock()
        .unwrap()
        .remove_where(|_| true)
        .unwrap();
    let (records, next, _) =
        source.export_sync_records(&public, None, true, false, AccountSyncVersion::V2);
    assert!(
        records.is_empty(),
        "erasure invalidates index positions and old payload selectors"
    );
    assert!(next.is_none());
}

#[test]
fn known_account_index_skips_unchanged_group_rows_and_invalidates_erased_routes() {
    let (_dir, source, _receiver) = sibling_nodes();
    let conversation = ConversationId::new([77; 32]);
    let record = |index: u64, plaintext: &[u8]| {
        let mut id = [0; 32];
        id[..8].copy_from_slice(&index.to_le_bytes());
        source
            .received
            .lock()
            .unwrap()
            .record(
                conversation,
                source.user_id(),
                index,
                plaintext,
                EventId::new(id),
            )
            .unwrap();
    };
    for index in 0..500 {
        record(index, b"group plaintext");
    }
    let before = source.received.lock().unwrap().body_reads();
    for _ in 0..3 {
        source.known_account_ids().unwrap();
    }
    assert_eq!(source.received.lock().unwrap().body_reads(), before);
    record(500, b"one group append");
    source.known_account_ids().unwrap();
    assert_eq!(source.received.lock().unwrap().body_reads(), before);
    let other = "a".repeat(32);
    let envelope = super::super::DmEnvelope::new(
        source.account_id(),
        other.clone(),
        [11; 32],
        b"body".to_vec(),
    )
    .encode();
    record(501, &envelope);
    assert!(source.known_account_ids().unwrap().contains(&other));
    assert_eq!(source.received.lock().unwrap().body_reads(), before);
    source
        .received
        .lock()
        .unwrap()
        .remove_where(|entry| entry.wall_clock == 501)
        .unwrap();
    let after_erase = source.received.lock().unwrap().body_reads();
    assert!(
        !source.known_account_ids().unwrap().contains(&other),
        "erased first-DM metadata must not retain authority"
    );
    assert_eq!(source.received.lock().unwrap().body_reads(), after_erase);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn account_plain_attachment_can_resume_from_a_certified_replica() {
    check_plain_replica(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn account_plain_folder_restores_nested_contents_from_a_certified_replica() {
    check_plain_replica(true).await;
}

async fn check_plain_replica(folder: bool) {
    use tokio::net::TcpListener;
    let (dir, replica, receiver) = sibling_nodes();
    let origin = open_sibling(&dir.path().join("origin"), &Account::generate());
    replica.set_attachment_global_auto(true).unwrap();
    replica
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    receiver
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();

    let origin_socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let replica_socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&replica, &origin, origin_socket.local_addr().unwrap());
    sibling_peer(&origin, &replica, replica_socket.local_addr().unwrap());
    let peer = sibling_peer(&receiver, &replica, replica_socket.local_addr().unwrap());
    let origin_task = tokio::spawn(
        origin
            .clone()
            .run_accept_loop_without_account_repair(origin_socket),
    );
    let replica_task = tokio::spawn(
        replica
            .clone()
            .run_accept_loop_without_account_repair(replica_socket),
    );
    let bytes = vec![0xAB; 384 * 1024];
    let path = dir
        .path()
        .join(if folder { "reports" } else { "from-origin.bin" });
    if folder {
        std::fs::create_dir_all(path.join("nested/empty")).unwrap();
        std::fs::write(path.join("nested/data.bin"), &bytes).unwrap();
    } else {
        std::fs::write(&path, &bytes).unwrap();
    }
    let (_, file) = origin
        .enqueue_plain_file_to_account_progress_expiring_if(
            &replica.account_id(),
            &path,
            crate::file::FileKind::File,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        // A bounded direct sync can leave its prepared cursor stale while the
        // signed manifest is still being installed in the receiving profile.
        while replica.file_progress(file).unwrap().is_none() {
            match replica
                .test_sync_dm_manifest_by_user_id(&origin.user_id())
                .await
            {
                Ok(()) | Err(crate::node::session::SessionError::Store(LogError::StaleCursor)) => {}
                Err(error) => panic!("original manifest synchronization failed: {error}"),
            }
            if replica.file_progress(file).unwrap().is_none() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
        while !replica.file_ready_to_save(file).unwrap() {
            origin.test_flush_file_by_conv(file).await;
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the authorized original sender populated the local replica");
    origin_task.abort();
    let _ = origin_task.await;

    let (cards, _, _) = replica.export_sync_records(
        &receiver.identity.public(),
        None,
        false,
        true,
        AccountSyncVersion::V2,
    );
    receiver
        .apply_account_history_page(&cards, AccountSyncVersion::V2)
        .unwrap();
    replica
        .set_device_sync_category(SyncCategory::Attachments, false)
        .unwrap();
    assert!(matches!(
        receiver
            .pull_account_attachment_inner(&peer, file, AccountSyncVersion::V2, true)
            .await
            .unwrap(),
        AttachmentOutcome::SourceDisabled
    ));
    assert!(!receiver.file_ready_to_save(file).unwrap());
    replica
        .set_device_sync_category(SyncCategory::Attachments, true)
        .unwrap();
    receiver
        .pull_account_attachment_inner(&peer, file, AccountSyncVersion::V2, true)
        .await
        .unwrap();
    let exported = if folder {
        let downloads = dir.path().join("downloads");
        std::fs::create_dir(&downloads).unwrap();
        let saved = receiver.save_file_into_dir(file, &downloads).unwrap();
        assert_eq!(saved.file_name().unwrap(), "reports");
        assert!(saved.join("nested/empty").is_dir());
        saved.join("nested/data.bin")
    } else {
        let dest = dir.path().join("replicated.bin");
        receiver.save_file(file, &dest).unwrap();
        dest
    };
    assert_eq!(std::fs::read(&exported).unwrap(), bytes);
    let downloaded = dir
        .path()
        .join("receiver")
        .join(format!(".raw-{}.bin", hex::encode(file.as_bytes())));
    let index = dir
        .path()
        .join("receiver")
        .join(format!(".raw-recv-{}.index", hex::encode(file.as_bytes())));
    assert!(downloaded.is_file() && index.is_file());
    let conversation = account_conversation_id(&receiver.account_id(), &origin.account_id());
    receiver.clear_conversation(conversation).unwrap();
    assert!(!downloaded.exists() && !index.exists());
    assert!(exported.is_file());
    replica_task.abort();
    let _ = replica_task.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stalled_account_attachment_does_not_block_history_and_policy_off_cancels_it() {
    use tokio::net::TcpListener;
    let (dir, source, receiver) = sibling_nodes();
    for node in [&source, &receiver] {
        node.set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
    }
    let path = dir.path().join("stalled.txt");
    std::fs::write(&path, b"retained bytes").unwrap();
    source
        .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let (cards, _, _) = source.export_sync_records(
        &receiver.identity.public(),
        None,
        false,
        true,
        AccountSyncVersion::V2,
    );
    receiver
        .apply_account_history_page(&cards, AccountSyncVersion::V2)
        .unwrap();
    for index in 0..40 {
        source
            .enqueue_to_account(
                &source.account_id(),
                format!("history-{index}").as_bytes(),
                None,
            )
            .await
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let started = Arc::new(tokio::sync::Notify::new());
    let (cancelled_tx, mut cancelled) = tokio::sync::watch::channel(false);
    let continuation_waiting = Arc::new(tokio::sync::Notify::new());
    let (release_history, history_gate) = tokio::sync::watch::channel(false);
    let server_source = source.clone();
    let server_started = started.clone();
    let server_continuation_waiting = continuation_waiting.clone();
    let server = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = accepted.unwrap();
                    let source = server_source.clone();
                    let started = server_started.clone();
                    let cancelled = cancelled_tx.clone();
                    let continuation_waiting = server_continuation_waiting.clone();
                    let mut history_gate = history_gate.clone();
                    connections.spawn(async move {
                        let Ok(mut io) = source.privacy_accept(stream).await else { return; };
                        let Ok(bytes) = io.recv().await else { return; };
                        let Some((version, request)) = AccountHistoryFrame::decode_versioned(&bytes) else { return; };
                        match request {
                            AccountHistoryFrame::SessionRequest { .. } | AccountHistoryFrame::DocumentsRequest {..} | AccountHistoryFrame::AttachmentRequestChecked {..} => {},
                            AccountHistoryFrame::Request { account_id, cursor, known_digest, wanted, .. } => {
                                if cursor.is_some() {
                                    continuation_waiting.notify_one();
                                    history_gate.wait_for(|released| *released).await.unwrap();
                                }
                                source.serve_account_history(&mut io, version, &account_id, cursor, known_digest, wanted).await;
                            }
                            AccountHistoryFrame::AttachmentRequest { .. } => {
                                started.notify_one();
                                // No reply: only receiver cancellation can close this channel promptly.
                                assert!(io.recv().await.is_err());
                                cancelled.send_replace(true);
                            }
                            // Frozen legacy implementations close unknown optional requests.
                            _ => {},
                        }
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    });
    let phases = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let phase_clock = std::time::Instant::now();
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let phases = phases.clone();
        let source_public = source.identity.public();
        let receiver_public = receiver.identity.public();
        move |peer, event| {
            if peer != source_public
                && !(peer == receiver_public && event == "attachment_selection_begin")
            {
                return;
            }
            // Only fixed phase labels and elapsed time enter this bounded trace.
            let Some(phase) = [
                "history_begin after=false",
                "history_begin after=true",
                "history_end outcome=ok",
                "history_end outcome=capacity_busy",
                "history_end outcome=negotiation_timeout",
                "history_end outcome=noise_timeout",
                "history_end outcome=authorization",
                "history_end outcome=transport",
                "history_end outcome=storage",
                "history_end outcome=invalid_or_interrupted",
                "favorite_begin",
                "favorite_end failed=false",
                "favorite_end failed=true",
                "attachment_selection_begin",
            ]
            .into_iter()
            .find(|phase| *phase == event) else {
                return;
            };
            let mut phases = phases.lock().unwrap();
            if phases.len() == 64 {
                phases.pop_front();
            }
            phases.push_back((phase_clock.elapsed().as_millis(), phase));
        }
    }));
    let worker_started = tokio::time::Instant::now();
    let mut before_release_count = None;
    let mut last_readable = None;
    let mut stale_reads = 0usize;
    let worker = tokio::spawn(receiver.clone().run_account_history_loop());
    let outcome = async {
        // Cold authentication and legacy capability fallback are setup. Hold a
        // continuation page until the attachment is demonstrably stalled, so
        // history cannot finish before the measured liveness check begins.
        tokio::time::timeout(Duration::from_secs(15), async {
            started.notified().await;
            continuation_waiting.notified().await;
        })
        .await
        .map_err(|_| "setup did not reach the stalled attachment and held history continuation")?;
        // A pending read is not evidence that history is absent. Obtain a
        // readable snapshot while the continuation is still held, within the
        // original absolute window that excludes attachment read-timeout EOF.
        let count = tokio::time::timeout_at(worker_started + READ_TIMEOUT, async {
            loop {
                match receiver.account_history(&receiver.account_id(), 100) {
                    Ok(rows) => break Ok(rows.len()),
                    Err(NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {
                        stale_reads += 1;
                    }
                    Err(_) => break Err("held history snapshot failed"),
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .map_err(|_| "held history snapshot remained pending before the read timeout")??;
        before_release_count = Some(count);
        last_readable = Some((phase_clock.elapsed().as_millis(), count));
        if count >= 41 {
            return Err("history completed before the attachment stall was established");
        }
        // A durable release also admits all later continuation pages.
        release_history.send_replace(true);
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match receiver.account_history(&receiver.account_id(), 100) {
                    Ok(rows) => {
                        last_readable = Some((phase_clock.elapsed().as_millis(), rows.len()));
                        if rows.len() >= 41 {
                            break Ok(());
                        }
                    }
                    Err(NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {
                        stale_reads += 1;
                    }
                    Err(_) => break Err("history snapshot failed while attachment was stalled"),
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .map_err(|_| "history did not progress while the attachment remained stalled")??;
        if *cancelled.borrow() {
            return Err("attachment closed before its policy was disabled");
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            receiver
                .set_device_sync_category(SyncCategory::Attachments, false)
                .unwrap();
            cancelled.wait_for(|closed| *closed).await.unwrap();
        })
        .await
        .map_err(|_| "disabling attachments did not close the pending network exchange")?;
        // No attachment task existed before this worker. Observe EOF before
        // its earliest possible read timeout, so timeout cannot impersonate
        // policy cancellation even when fixture setup was unusually slow.
        if worker_started.elapsed() >= READ_TIMEOUT {
            return Err("cancellation evidence is inconclusive after the earliest read timeout");
        }
        Ok(())
    }
    .await;
    if outcome.is_err() {
        eprintln!(
            "stalled attachment elapsed_ms={} before_release_count={before_release_count:?} last_readable={last_readable:?} stale_reads={stale_reads} history_released={} attachment_closed={} receiver_capacity={:?} source_capacity={:?} phases={:?}",
            worker_started.elapsed().as_millis(),
            *release_history.borrow(),
            *cancelled.borrow(),
            receiver.sessions.test_capacity_snapshot(),
            source.sessions.test_capacity_snapshot(),
            phases.lock().unwrap(),
        );
    }
    *receiver.account_client_test_hook.lock().unwrap() = None;
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    outcome.expect(
        "history stays live and disabling attachments cancels its pending network exchange",
    );
}

#[tokio::test]
async fn archive_authorization_transition_rebuilds_cached_membership_selection() {
    let (dir, source, receiver) = sibling_nodes();
    let owner = open_sibling(&dir.path().join("external-owner"), &Account::generate());
    let channel = owner
        .create_channel_invited("private", vec![source.identity.public()])
        .await
        .unwrap();
    let copy_public = |from: &Node, to: &Node| {
        let events: Vec<_> = from
            .log
            .lock()
            .unwrap()
            .events(&channel)
            .unwrap()
            .into_iter()
            .collect();
        let mut log = to.log.lock().unwrap();
        for event in events {
            if log.get(&event.id).unwrap().is_none() {
                log.append(event).unwrap();
            }
        }
        drop(log);
        to.process_channel(channel);
        crate::node::test_support::settle_group_metadata(to, channel);
    };
    copy_public(&owner, &source);
    source.accept_channel_invite(channel).await.unwrap();
    copy_public(&source, &owner);
    source
        .send_channel_message(channel, b"accepted only")
        .await
        .unwrap();
    let retained = source
        .log
        .lock()
        .unwrap()
        .events(&channel)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == crate::eventlog::EventKind::Message)
        .unwrap()
        .id;
    copy_public(&source, &owner);
    owner
        .remove_channel_member(channel, &source.user_id())
        .await
        .unwrap();
    copy_public(&owner, &source);
    owner
        .add_channel_member(channel, source.identity.public())
        .await
        .unwrap();
    copy_public(&owner, &source);
    // No accepted device from this account remains. The retained row must be
    // withheld until the source accepts its new, signed membership lifetime.
    let public = receiver.identity.public();
    let (rows, _, _) =
        source.export_sync_records(&public, None, true, false, AccountSyncVersion::V2);
    assert!(rows.is_empty());
    assert_eq!(source.account_archive_cache.lock().unwrap().builds, 1);
    source.accept_channel_invite(channel).await.unwrap();
    let (rows, _, _) =
        source.export_sync_records(&public, None, true, false, AccountSyncVersion::V2);
    assert_eq!(rows.len(), 1);
    assert!(
        matches!(&rows[0], HistoryRecord::Channel(row) if row.event_id == *retained.as_bytes())
    );
    assert_eq!(source.account_archive_cache.lock().unwrap().builds, 2);
}

// Exact-ID observation belongs off the current-thread network runtime. The
// observation must wait for a current writer rather than miss its short gaps.
async fn original_history_received(
    receiver: &Arc<Node>,
    original: Arc<HashSet<crate::eventlog::EventId>>,
) -> bool {
    receiver
        .account_blocking(move |node| {
            let received = node
                .received
                .lock()
                .expect("received history mutex not poisoned");
            for id in original.iter() {
                if received.entry(*id)?.is_none() {
                    return Ok(false);
                }
            }
            Ok(true)
        })
        .await
        .expect("the admitted history observation completes on the blocking owner")
}

#[tokio::test]
async fn original_history_observation_waits_for_writer_without_blocking_network_runtime() {
    let (_dir, source, receiver) = sibling_nodes();
    source
        .enqueue_to_account(&source.account_id(), b"durable original", None)
        .await
        .unwrap();
    let original: Arc<HashSet<_>> = Arc::new(
        source
            .account_history(&source.account_id(), 10)
            .unwrap()
            .into_iter()
            .map(|row| row.id)
            .collect(),
    );
    assert_eq!(
        original.len(),
        1,
        "the contention control needs an actual original record"
    );
    let (records, _, _) = source.export_sync_records(
        &receiver.identity.public(),
        None,
        true,
        false,
        AccountSyncVersion::V2,
    );
    receiver
        .apply_account_history_page(&records, AccountSyncVersion::V2)
        .unwrap();
    assert!(original_history_received(&receiver, original.clone()).await);

    let (entered, held) = tokio::sync::oneshot::channel();
    let (release, gate) = std::sync::mpsc::channel();
    let held_receiver = receiver.clone();
    let writer = tokio::task::spawn_blocking(move || {
        let _writing = held_receiver.received.lock().unwrap();
        entered.send(()).unwrap();
        // A bounded real thread also retires if the observation assertion fails.
        let _ = gate.recv_timeout(Duration::from_secs(5));
    });
    tokio::time::timeout(Duration::from_secs(5), held)
        .await
        .unwrap()
        .unwrap();
    let observation = original_history_received(&receiver, original);
    tokio::pin!(observation);
    assert!(
        futures_util::poll!(observation.as_mut()).is_pending(),
        "a busy writer must queue the exact-ID read, not report a false missing prefix"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(20), observation.as_mut())
            .await
            .is_err(),
        "the current-thread network runtime must remain live while the exact-ID read waits for the writer"
    );
    release.send(()).unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(5), observation)
            .await
            .unwrap(),
        "the actual durable original must be observed after releasing the writer"
    );
    writer.await.unwrap();
}

#[tokio::test]
async fn account_history_worker_reaches_original_archive_while_source_keeps_appending() {
    use tokio::net::TcpListener;
    let (_dir, source, receiver) = sibling_nodes();
    for index in 0..96 {
        source
            .enqueue_to_account(
                &source.account_id(),
                format!("original-{index}").as_bytes(),
                None,
            )
            .await
            .unwrap();
    }
    let original: Arc<HashSet<_>> = Arc::new(
        source
            .account_history(&source.account_id(), 200)
            .unwrap()
            .into_iter()
            .map(|row| row.id)
            .collect(),
    );
    assert_eq!(original.len(), 96);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let pages = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let served_pages = pages.clone();
    let continuations = Arc::new(std::sync::Mutex::new(Vec::new()));
    let served_continuations = continuations.clone();
    let writer_released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let released = writer_released.clone();
    let (append_entered, append_ready) = tokio::sync::oneshot::channel();
    let (release_append, append_gate) = std::sync::mpsc::channel();
    let provider = move |server_source: Arc<Node>, listener: TcpListener| async move {
        let mut first_append = Some((append_entered, append_gate));
        loop {
            let (mut io, bytes) = accept_legacy_account_request(&listener, &server_source).await;
            let (
                version,
                AccountHistoryFrame::Request {
                    account_id,
                    cursor,
                    known_digest,
                    wanted,
                    ..
                },
            ) = AccountHistoryFrame::decode_versioned(&bytes).unwrap()
            else {
                panic!("expected history request");
            };
            let served = server_source
                .serve_account_history(&mut io, version, &account_id, cursor, known_digest, wanted)
                .await;
            if !served {
                break;
            }
            if let Some(cursor) = cursor {
                served_continuations.lock().unwrap().push(cursor);
            }
            let index = served_pages.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let writer = if let Some((entered, gate)) = first_append.take() {
                let source = server_source.clone();
                let released = released.clone();
                let (locked, admitted) = tokio::sync::oneshot::channel();
                let writer = tokio::task::spawn_blocking(move || {
                    let _sent = source.sentlog.lock().unwrap();
                    locked.send(()).unwrap();
                    let _ = gate.recv_timeout(Duration::from_secs(5));
                    released.store(true, std::sync::atomic::Ordering::SeqCst);
                });
                admitted.await.unwrap();
                entered.send(()).unwrap();
                Some(writer)
            } else {
                None
            };
            // Durable acceptance is synchronous. A simulated remote source must
            // not share the receiver's reactor while waiting for its own store.
            server_source
                .enqueue_to_account(
                    &server_source.account_id(),
                    format!("concurrent-{index}").as_bytes(),
                    None,
                )
                .await
                .unwrap();
            if let Some(writer) = writer {
                writer.await.unwrap();
            }
        }
    };
    let mut server = crate::node::test_support::IndependentPeerRuntime::start_multithreaded_with(
        source.clone(),
        listener,
        provider,
    )
    .await;
    server.launch();
    let worker = tokio::spawn(receiver.clone().run_account_history_loop());
    // Qualify the first admitted append separately from continuation progress.
    // The receiver must import an actual page while the source's writer is held.
    let admitted = tokio::time::timeout(Duration::from_secs(5), append_ready).await;
    let first_import = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let original = original.clone();
            let imported = receiver
                .account_blocking(move |node| {
                    let received = node.received.lock().unwrap();
                    for id in original.iter() {
                        if received.entry(*id)?.is_some() {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                })
                .await?;
            if imported {
                break Ok::<(), NodeError>(());
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    let imported_while_writer_held = !writer_released.load(std::sync::atomic::Ordering::SeqCst);
    let _ = release_append.send(());
    let progress_started = std::time::Instant::now();
    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if original_history_received(&receiver, original.clone()).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let imported_originals = receiver.received.try_lock().ok().map(|received| {
        original
            .iter()
            .filter(|id| received.entry(**id).unwrap().is_some())
            .count()
    });
    eprintln!(
        "growing history: elapsed_ms={} pages={} original_count={} imported_original_count={imported_originals:?}",
        progress_started.elapsed().as_millis(),
        pages.load(std::sync::atomic::Ordering::SeqCst),
        original.len(),
    );
    server.stop().await;
    worker.abort();
    let _ = worker.await;
    receiver.runtime_work.close();
    receiver.sessions.clear();
    receiver.runtime_work.drain().await;
    // Check the public projection after stopping the ever-growing writer. Its
    // full decrypting read is acceptance evidence, not continuation latency.
    let imported: HashSet<_> = receiver
        .account_history(&receiver.account_id(), 20_000)
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert!(original.is_subset(&imported));
    admitted
        .expect("the source must admit its actual append writer before progress measurement")
        .expect("the source must publish append admission");
    first_import
        .expect("the receiver must import a page while the source writer is held")
        .expect("the admitted first-page observation must succeed");
    assert!(
        imported_while_writer_held,
        "a simulated remote source's blocked writer parked the receiver reactor"
    );
    assert!(
        continuations.lock().unwrap().len() >= 3,
        "the source must change between at least three continuation pages"
    );
    assert!(
        continuations.lock().unwrap()[..3]
            .windows(2)
            .all(|pair| pair[0] < pair[1]),
        "ordinary appends must advance the exclusive cursor instead of replaying a prefix"
    );
    outcome.expect("append-only source changes must preserve forward cursor progress");
}

// Cold history and document exchanges can hit the five-second admission
// backoff. Establish an idle pair before starting the publication deadline.
// Neither host has periodic account repair to mask a missed wake.
async fn idle_publication_pair(
    source: &Arc<Node>,
    receiver: &Arc<Node>,
) -> tokio::task::JoinSet<()> {
    let source_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let receiver_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(receiver, source, source_listener.local_addr().unwrap());
    sibling_peer(source, receiver, receiver_listener.local_addr().unwrap());
    let mut servers = tokio::task::JoinSet::new();
    // Exercise one publication direction. A second cold history consumer
    // would race the measured receiver for the same account admission slots.
    servers.spawn(
        source
            .clone()
            .run_inbound_connections_for_test(source_listener),
    );
    servers.spawn(
        receiver
            .clone()
            .run_inbound_connections_for_test(receiver_listener),
    );
    // Admit the real startup Wake before cold pulls compete for the same
    // sockets. Its pending demand is retained until the receiver starts.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let startup = source.account_wake_token_for_test();
    let expected = receiver.identity.public();
    let ack = format!("wake_send_ack revision={}", startup.1);
    let ready = Arc::new(tokio::sync::Notify::new());
    {
        let mut hook = source.account_client_test_hook.lock().unwrap();
        assert!(hook.is_none());
        let ready = ready.clone();
        *hook = Some(Arc::new(move |peer, phase| {
            if peer == expected && phase == ack {
                ready.notify_one();
            }
        }));
    }
    servers.spawn(source.clone().run_account_wake_loop());
    let result = tokio::time::timeout_at(deadline, ready.notified()).await;
    *source.account_client_test_hook.lock().unwrap() = None;
    result.expect("cold sibling setup must acknowledge the startup Wake");
    assert!(receiver.received_wake_for_test(source, startup));

    servers.spawn(receiver.clone().run_account_history_loop_with_tick(None));
    let device = source.user_id();
    let phases = || {
        receiver
            .device_sync_status()
            .into_iter()
            .find(|status| status.device_id == device)
            .map(|status| (status.phase, status.document_phase))
    };
    tokio::time::timeout_at(deadline, async {
        while phases() != Some((SyncPhase::UpToDate, SyncPhase::UpToDate)) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("cold sibling setup after Wake stalled at {:?}", phases()));
    servers
}

#[tokio::test]
async fn idle_publication_pair_receives_startup_wake_before_cold_history() {
    let (_dir, source, receiver) = sibling_nodes();
    for node in [&source, &receiver] {
        node.set_device_sync_category(SyncCategory::Appearance, true)
            .unwrap();
    }
    let expected = source.identity.public();
    let startup = format!(
        "wake_received revision={}",
        source.account_wake_token_for_test().1
    );
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let events = events.clone();
        move |peer, phase| {
            if peer == expected && (phase == startup || phase.starts_with("history_begin ")) {
                let mut events = events.lock().unwrap();
                if events.len() < 2 {
                    events.push(if phase == startup { "wake" } else { "history" });
                }
            }
        }
    }));
    let mut servers = idle_publication_pair(&source, &receiver).await;
    servers.shutdown().await;
    *receiver.account_client_test_hook.lock().unwrap() = None;
    assert_eq!(*events.lock().unwrap(), ["wake", "history"]);
}

#[tokio::test]
async fn phone_history_reaches_an_idle_sibling_before_periodic_repair() {
    use crate::node::{
        BackfillRecord, DmEnvelope, MessageBody, conversation::account_conversation_id,
    };
    let (_dir, source, receiver) = sibling_nodes();
    let own = source.account_id();
    let other = Account::generate().account_id();
    let row = BackfillRecord {
        from: own.clone(),
        conv: *account_conversation_id(&own, &other).as_bytes(),
        event_id: [43; 32],
        wall_clock: crate::node::node::now_millis(),
        plaintext: DmEnvelope::new(
            own,
            other.clone(),
            [43; 32],
            MessageBody::new(b"phone copy".to_vec(), None).encode(),
        )
        .encode(),
    };
    let mut servers = idle_publication_pair(&source, &receiver).await;
    let before = source.account_wake_token_for_test();
    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        source
            .publish_phone_history(std::slice::from_ref(&row))
            .unwrap();
        source.publish_phone_history(&[row]).unwrap();
        let published = source.account_wake_token_for_test();
        assert_eq!(published.1, before.1 + 1);
        loop {
            let rows = receiver.account_history(&other, 8).unwrap();
            if !rows.is_empty() && receiver.received_wake_for_test(&source, published) {
                assert_eq!(rows.len(), 1);
                assert!(rows[0].from_me);
                assert_eq!(rows[0].text, b"phone copy");
                assert_eq!(rows[0].id.as_bytes(), &[43; 32]);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    servers.shutdown().await;
    outcome.expect(
        "phone history publication must wake the certified sibling within five seconds without periodic repair",
    );
}

#[tokio::test]
async fn account_preference_local_edit_wakes_sibling_before_periodic_retry() {
    let (_dir, source, receiver) = sibling_nodes();
    for node in [&source, &receiver] {
        node.set_device_sync_category(SyncCategory::Appearance, true)
            .unwrap();
    }
    let mut servers = idle_publication_pair(&source, &receiver).await;
    let before = source.account_wake_token_for_test();
    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        source
            .set_account_preference(
                SyncCategory::Appearance,
                "theme".into(),
                Some("dark".into()),
            )
            .unwrap();
        let published = source.account_wake_token_for_test();
        assert!(published.1 > before.1);
        loop {
            if receiver.received_wake_for_test(&source, published)
                && receiver
                    .account_preferences(SyncCategory::Appearance)
                    .iter()
                    .any(|record| record.value.as_deref() == Some("dark"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    servers.shutdown().await;
    outcome.expect(
        "local preference publication must wake the certified sibling within five seconds without periodic repair",
    );
}

#[tokio::test]
async fn account_wake_requires_exact_linked_noise_identity_and_deduplicates_revisions() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    let (dir, source, sibling) = sibling_nodes();
    let outsider = open_sibling(&dir.path().join("outsider"), &Account::generate());
    let admitted = Arc::new(AtomicUsize::new(0));
    *source.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let expected = sibling.identity.public();
        let admitted = admitted.clone();
        move |peer, frame| {
            assert!(peer == expected && matches!(frame, AccountHistoryFrame::Wake { .. }));
            admitted.fetch_add(1, Ordering::Relaxed);
            Box::pin(async {})
        }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server_source = source.clone();
    let server = tokio::spawn(async move {
        for _ in 0..3 {
            let (stream, _) = listener.accept().await.unwrap();
            let io = server_source.privacy_accept(stream).await.unwrap();
            server_source.serve_connection(io).await;
        }
    });
    for (index, sender) in [&outsider, &sibling, &sibling].into_iter().enumerate() {
        let mut io = sender
            .privacy_dial(address, &source.identity.public())
            .await
            .unwrap();
        send_frame(
            &mut io,
            AccountSyncVersion::V2,
            &AccountHistoryFrame::Wake {
                account_id: source.account_id(),
                epoch: [7; 16],
                revision: 1,
            },
        )
        .await
        .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(2), io.recv())
            .await
            .unwrap();
        if index == 0 {
            assert!(
                reply.is_err(),
                "an unrelated Noise identity gets no wake acknowledgement"
            );
        } else {
            assert!(matches!(
                AccountHistoryFrame::decode_versioned(&reply.unwrap()),
                Some((
                    AccountSyncVersion::V2,
                    AccountHistoryFrame::WakeAck {
                        epoch,
                        revision: 1
                    }
                )) if epoch == [7; 16]
            ));
        }
        let notified = tokio::time::timeout(
            Duration::from_millis(30),
            source.account_sync_notify.notified(),
        )
        .await;
        assert_eq!(
            notified.is_ok(),
            index == 1,
            "only the first certified revision wakes a pull"
        );
        assert_eq!(admitted.load(Ordering::Relaxed), index);
    }
    server.await.unwrap();
}

#[tokio::test]
async fn legacy_sibling_rejects_optional_wake_once_and_periodic_history_still_repairs() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    let (_dir, source, legacy) = sibling_nodes();
    for node in [&source, &legacy] {
        node.set_device_sync_category(SyncCategory::Appearance, true)
            .unwrap();
    }
    let source_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let legacy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&legacy, &source, source_listener.local_addr().unwrap());
    sibling_peer(&source, &legacy, legacy_listener.local_addr().unwrap());
    let attempts = Arc::new(AtomicUsize::new(0));
    let legacy_attempts = attempts.clone();
    let legacy_server_node = legacy.clone();
    let legacy_server = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = legacy_listener.accept() => {
                    let (stream, _) = accepted.unwrap();
                    let node = legacy_server_node.clone(); let attempts = legacy_attempts.clone();
                    connections.spawn(async move {
                        let Ok(mut io) = node.privacy_accept(stream).await else { return; };
                        let Ok(bytes) = io.recv().await else { return; };
                        let Some((version, request)) = AccountHistoryFrame::decode_versioned(&bytes) else { return; };
                        match request {
                            AccountHistoryFrame::SessionRequest { .. } | AccountHistoryFrame::DocumentsRequest {..} => {},
                            AccountHistoryFrame::Wake { .. } => { attempts.fetch_add(1, Ordering::SeqCst); }
                            AccountHistoryFrame::Request { account_id, cursor, known_digest, wanted, .. } => {
                                node.serve_account_history(&mut io, version, &account_id, cursor, known_digest, wanted).await;
                            }
                            // Frozen legacy implementations close unknown optional requests.
                            _ => {},
                        }
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    });
    // Use the full host, but let the authenticated cold pulls finish before
    // testing rejection. Local socket pressure is not a legacy peer's decision.
    let primed = Arc::new(tokio::sync::Notify::new());
    let (cooldown, mut observed) = tokio::sync::watch::channel(None::<u64>);
    *source.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let primed = primed.clone();
        let expected = legacy.identity.public();
        move |public, event| {
            if public != expected {
                return;
            }
            if event.starts_with("history_sweep_committed ") {
                primed.notify_one();
            } else if let Some(revision) = event.strip_prefix("remote_cooldown revision=") {
                cooldown.send_replace(Some(revision.parse().unwrap()));
            }
        }
    }));
    let (start, gate) = tokio::sync::oneshot::channel();
    let source_server = tokio::spawn(
        source
            .clone()
            .run_accept_loop_with_wake_gate(source_listener, gate),
    );
    assert!(RECONCILE_INTERVAL >= Duration::from_secs(300));
    let legacy_worker =
        tokio::spawn(legacy.clone().run_account_history_loop_with_tick(Some(
            tokio::time::interval(Duration::from_secs(1)),
        )));
    let mut stage = "initial history";
    let outcome = tokio::time::timeout(Duration::from_secs(13), async {
        primed.notified().await;
        while !legacy
            .device_sync_status()
            .iter()
            .any(|status| status.phase == SyncPhase::UpToDate)
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        stage = "initial Wake rejection";
        let initial = source.account_wake_token_for_test().1;
        start.send(()).expect("publisher must survive setup");
        drop(
            observed
                .wait_for(|seen| seen.is_some_and(|revision| revision >= initial))
                .await
                .unwrap(),
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        let before = source.account_wake_token_for_test().1;
        for value in ["dark", "light", "oled"] {
            source
                .set_account_preference(
                    SyncCategory::Appearance,
                    "theme".into(),
                    Some(value.into()),
                )
                .unwrap();
        }
        // A periodic pull may beat the publisher's debounce. Check that the
        // publisher actually considered the new revision under remote cooldown.
        stage = "new publication under remote cooldown";
        let published = source.account_wake_token_for_test().1;
        assert!(published > before);
        drop(
            observed
                .wait_for(|seen| seen.is_some_and(|revision| revision >= published))
                .await
                .unwrap(),
        );
        stage = "periodic history repair";
        loop {
            if legacy
                .account_preferences(SyncCategory::Appearance)
                .iter()
                .any(|record| record.value.as_deref() == Some("oled"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            1,
            "unsupported peers stay in capability cooldown while ordinary pulls repair"
        );
    })
    .await;
    source_server.abort();
    legacy_server.abort();
    legacy_worker.abort();
    let _ = source_server.await;
    let _ = legacy_server.await;
    let _ = legacy_worker.await;
    outcome.unwrap_or_else(|_| panic!("legacy sibling stalled during {stage}"));
}

#[tokio::test]
async fn account_network_children_retain_retirement_admission_until_cancelled() {
    use tokio::net::TcpListener;
    for wake in [false, true] {
        let (_dir, local, remote) = sibling_nodes();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        sibling_peer(&local, &remote, listener.local_addr().unwrap());
        let (started, ready) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut io = remote.privacy_accept(stream).await.unwrap();
            io.recv().await.unwrap();
            started.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        // Drive the parent only until the peer has a request. If it keeps
        // dispatching after close, a refused admission can end the loop and
        // drop its JoinSet before we observe the still-blocked child.
        let mut worker = Box::pin(async {
            if wake {
                local.clone().run_account_wake_loop().await;
            } else {
                local.clone().run_account_history_loop().await;
            }
        });
        tokio::select! {
            () = &mut worker => panic!("account worker stopped before request (wake={wake})"),
            result = tokio::time::timeout(Duration::from_secs(2), ready) => result.unwrap().unwrap(),
        }
        local.runtime_work.close();
        assert!(
            tokio::time::timeout(Duration::from_millis(30), local.runtime_work.drain())
                .await
                .is_err(),
            "an admitted account network child must remain visible to retirement (wake={wake})"
        );
        drop(worker);
        tokio::time::timeout(Duration::from_secs(2), local.runtime_work.drain())
            .await
            .unwrap();
        server.abort();
        let _ = server.await;
    }
}

fn group_inventory_snapshot_for(
    node: &Node,
    key: &crate::node::AccountDocumentKey,
    expected_name: &str,
) -> Option<(
    crate::node::DocumentVersion,
    crate::node::GroupInventoryReference,
)> {
    let document = node
        .account_document(key)
        .unwrap_or_else(|_| panic!("canonical inventory document read must succeed"))?;
    let crate::node::AccountDocumentKey::GroupInventory {
        channel,
        source_device,
    } = key
    else {
        panic!("inventory observation requires an exact source key");
    };
    assert!(
        document.meta.key == *key
            && document.meta.writer_device == *source_device
            && !document.meta.tombstone,
        "canonical inventory must retain its exact positive source identity"
    );
    let reference: crate::node::GroupInventoryReference =
        serde_json::from_slice(document.payload())
            .unwrap_or_else(|_| panic!("canonical inventory payload must decode"));
    assert!(
        reference.channel_id == *channel
            && reference.source_device == *source_device
            && reference.name == expected_name,
        "canonical inventory must describe the expected group and source"
    );
    Some((document.meta.version(), reference))
}

fn group_inventory_version_for(
    node: &Node,
    key: &crate::node::AccountDocumentKey,
    expected_name: &str,
) -> Option<crate::node::DocumentVersion> {
    group_inventory_snapshot_for(node, key, expected_name).map(|(version, _)| version)
}

#[tokio::test]
async fn local_group_hides_ui_reference_without_hiding_canonical_inventory() {
    let (_dir, source, _receiver) = sibling_nodes();
    let name = "Canonical local group";
    let channel = source.create_channel(name, vec![]).await.unwrap();
    source.prepare_account_group_fanout(channel).await.unwrap();
    let channel_id = hex::encode(channel.as_bytes());
    let key = crate::node::AccountDocumentKey::GroupInventory {
        channel: channel_id.clone(),
        source_device: source.user_id(),
    };
    assert!(source.channels.lock().unwrap().state(&channel).is_some());
    assert!(source.channel_shared_reference(channel).is_none());
    assert!(group_inventory_version_for(&source, &key, name).is_some());
    assert!(
        source
            .group_inventory_references()
            .contains_key(&channel_id)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn account_wake_keeps_mandatory_controls_live_with_optional_categories_off() {
    mandatory_account_wake_case(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn account_wake_requires_fresh_inventory_despite_received_owner_access() {
    mandatory_account_wake_case(true).await;
}

#[derive(Debug, Eq, PartialEq)]
enum HeldInventoryOwnerState {
    Owner,
    PendingStaleCursor,
    PendingReconciling,
    Rejected(crate::node::AccountGroupRole, &'static str),
    UnexpectedError(&'static str),
}
fn held_inventory_owner_state(
    access: &Result<
        (
            crate::node::AccountGroupRole,
            crate::node::AccountGroupExecution,
        ),
        NodeError,
    >,
) -> HeldInventoryOwnerState {
    use crate::node::{AccountGroupExecution, AccountGroupRole};
    match access {
        Ok((AccountGroupRole::Owner, _)) => HeldInventoryOwnerState::Owner,
        Ok((AccountGroupRole::Unknown, AccountGroupExecution::Reconciling)) => {
            HeldInventoryOwnerState::PendingReconciling
        }
        Err(NodeError::Log(LogError::StaleCursor)) => HeldInventoryOwnerState::PendingStaleCursor,
        Ok((role, execution)) => HeldInventoryOwnerState::Rejected(
            *role,
            match execution {
                AccountGroupExecution::Local => "local",
                AccountGroupExecution::ViaDevice(_) => "via_device",
                AccountGroupExecution::WaitingForDevice => "waiting_for_device",
                AccountGroupExecution::RequiresUpgrade => "requires_upgrade",
                AccountGroupExecution::Reconciling => "reconciling",
            },
        ),
        Err(NodeError::Log(_)) => HeldInventoryOwnerState::UnexpectedError("log"),
        Err(NodeError::Authorization(_)) => {
            HeldInventoryOwnerState::UnexpectedError("authorization")
        }
        Err(_) => HeldInventoryOwnerState::UnexpectedError("other"),
    }
}

fn received_owner_control_head(
    node: &Node,
    group: ConversationId,
    source: &crate::identity::device::PublicIdentity,
) -> Result<Option<crate::node::account_group::wire::GroupControlHead>, NodeError> {
    let key = crate::node::AccountDocumentKey::GroupControl {
        channel: hex::encode(group.as_bytes()),
        source_device: source.user_id(),
    };
    let Some(document) = node.account_document(&key)? else {
        return Ok(None);
    };
    let account = node.account.public().ed25519_pub;
    let head =
        crate::node::account_group::wire::GroupControlHead::decode(document.payload(), &account)
            .ok_or_else(|| {
                NodeError::Authorization("invalid received Owner control head".into())
            })?;
    if document.meta.tombstone
        || document.meta.key != key
        || document.meta.account_public != account
        || document.meta.writer_device != source.user_id()
        || document.meta.revision != head.revision
        || head.group != group
        || head.proof.public() != *source
        || !node.account_group_binding_current(&head.proof)
    {
        return Err(NodeError::Authorization(
            "received Owner control binding changed".into(),
        ));
    }
    Ok(Some(head))
}

fn current_signed_owner_grant_matches_source(
    current: &crate::node::account_group::wire::GroupControlHead,
    baseline: &crate::node::account_group::wire::GroupControlHead,
    account: &[u8; 32],
) -> bool {
    use crate::node::AccountGroupRole;
    current.valid(account)
        && baseline.valid(account)
        && current.revision >= baseline.revision
        && current.group == baseline.group
        && current.proof.public() == baseline.proof.public()
        && current.proof.account_id() == baseline.proof.account_id()
        && !current.access.unavailable
        && !baseline.access.unavailable
        && current.access.source.role == AccountGroupRole::Owner
        && current.access.observation.role == AccountGroupRole::Owner
        && baseline.access.source.role == AccountGroupRole::Owner
        && baseline.access.observation.role == AccountGroupRole::Owner
        && current.access.observation.owner == baseline.access.observation.owner
        && current
            .access
            .owner_proof
            .as_ref()
            .map(|proof| (proof.public(), proof.account_id()))
            == baseline
                .access
                .owner_proof
                .as_ref()
                .map(|proof| (proof.public(), proof.account_id()))
}

#[tokio::test]
async fn held_inventory_owner_evidence_rejects_signed_terminal_unavailable_and_unrelated_heads() {
    use crate::node::account_group::wire::GroupControlHead;
    use crate::node::{AccountGroupExecution, AccountGroupRole};
    let (_directory, source, other) = sibling_nodes();
    let group = source
        .create_channel("Signed Owner evidence", vec![])
        .await
        .unwrap();
    source.publish_account_group_access_for(group);
    let baseline = received_owner_control_head(&source, group, &source.identity.public())
        .unwrap()
        .unwrap();
    let account = source.account.public().ed25519_pub;
    assert!(current_signed_owner_grant_matches_source(
        &baseline, &baseline, &account
    ));
    // A newer signed canonical generation is not a new membership grant.
    let mut advanced_access = baseline.access.clone();
    advanced_access.observation.public_state[0] ^= 1;
    let advanced = GroupControlHead::new(
        &source.identity,
        group,
        baseline.revision + 1,
        source.own_group_proof(),
        advanced_access,
    );
    assert!(advanced.valid(&account));
    assert!(!advanced.access.compatible(&baseline.access));
    assert!(current_signed_owner_grant_matches_source(
        &advanced, &baseline, &account
    ));
    let observed = source
        .account_group_access(group)
        .map(|access| (access.role, access.execution));
    assert_eq!(
        held_inventory_owner_state(&observed),
        HeldInventoryOwnerState::Owner
    );
    assert_eq!(
        held_inventory_owner_state(&Err(NodeError::Log(LogError::StaleCursor))),
        HeldInventoryOwnerState::PendingStaleCursor
    );
    assert_eq!(
        held_inventory_owner_state(&Ok((
            AccountGroupRole::Unknown,
            AccountGroupExecution::Reconciling
        ))),
        HeldInventoryOwnerState::PendingReconciling
    );
    for unavailable in [false, true] {
        let mut access = baseline.access.clone();
        if unavailable {
            access.make_unavailable();
        } else {
            access.source.role = AccountGroupRole::Left;
            access.observation.role = AccountGroupRole::Left;
            access.observation.sources.clear();
        }
        let replacement = GroupControlHead::new(
            &source.identity,
            group,
            baseline.revision + 1,
            source.own_group_proof(),
            access,
        );
        assert!(
            replacement.valid(&account),
            "negative input must have a real valid source signature and wire shape"
        );
        assert!(!current_signed_owner_grant_matches_source(
            &replacement,
            &baseline,
            &account
        ));
    }
    let unrelated_group = other
        .create_channel("Unrelated signed Owner", vec![])
        .await
        .unwrap();
    other.publish_account_group_access_for(unrelated_group);
    let unrelated = received_owner_control_head(&other, unrelated_group, &other.identity.public())
        .unwrap()
        .unwrap();
    assert!(unrelated.valid(&account));
    assert!(!current_signed_owner_grant_matches_source(
        &unrelated, &baseline, &account
    ));
    assert!(matches!(
        held_inventory_owner_state(&Ok((
            AccountGroupRole::Left,
            AccountGroupExecution::Reconciling
        ))),
        HeldInventoryOwnerState::Rejected(AccountGroupRole::Left, _)
    ));
    assert!(matches!(
        held_inventory_owner_state(&Ok((
            AccountGroupRole::Dissolved,
            AccountGroupExecution::Reconciling
        ))),
        HeldInventoryOwnerState::Rejected(AccountGroupRole::Dissolved, _)
    ));
    assert!(matches!(
        held_inventory_owner_state(&Err(NodeError::Authorization("not logged".into()))),
        HeldInventoryOwnerState::UnexpectedError("authorization")
    ));
}

// These witnesses belong to actual server header-hook futures, not client tasks.
// A newer overlapping response must not erase an older still-live withheld header.
#[derive(Default)]
struct HeldInventoryHeaders {
    holders: Vec<(
        crate::identity::device::PublicIdentity,
        crate::node::AccountDocumentMeta,
        std::sync::Weak<()>,
    )>,
    overflowed: bool,
}

impl HeldInventoryHeaders {
    fn record(
        &mut self,
        peer: crate::identity::device::PublicIdentity,
        meta: crate::node::AccountDocumentMeta,
    ) -> Arc<()> {
        self.holders.retain(|(_, _, task)| task.strong_count() > 0);
        let task = Arc::new(());
        if self.holders.len() == 64 {
            self.overflowed = true;
        } else {
            self.holders.push((peer, meta, Arc::downgrade(&task)));
        }
        task
    }

    fn qualifying_live_count(
        &self,
        peer: &crate::identity::device::PublicIdentity,
        account: &[u8; 32],
        key: &crate::node::AccountDocumentKey,
        floor: &crate::node::DocumentVersion,
    ) -> usize {
        self.holders.iter().filter(|(actual, meta, task)| {
            task.strong_count() > 0 && actual == peer && meta.account_public == *account
                && meta.key == *key && !meta.tombstone
                && matches!(key, crate::node::AccountDocumentKey::GroupInventory { source_device, .. } if *source_device == meta.writer_device)
                && (meta.revision, &meta.writer_device, &meta.content_hash) >= (floor.revision, &floor.writer_device, &floor.content_hash)
        }).count()
    }

    fn holds(
        &self,
        peer: &crate::identity::device::PublicIdentity,
        account: &[u8; 32],
        key: &crate::node::AccountDocumentKey,
        floor: &crate::node::DocumentVersion,
        released: bool,
    ) -> bool {
        !released && !self.overflowed && self.qualifying_live_count(peer, account, key, floor) > 0
    }
}

#[tokio::test]
async fn held_inventory_headers_preserve_live_overlaps_and_reject_unqualified_holds() {
    let (_dir, source, receiver) = sibling_nodes();
    let channel = source
        .create_channel("Held inventory witnesses", vec![])
        .await
        .unwrap();
    source.prepare_account_group_fanout(channel).await.unwrap();
    let key = crate::node::AccountDocumentKey::GroupInventory {
        channel: hex::encode(channel.as_bytes()),
        source_device: source.user_id(),
    };
    let first = source.account_document_meta(&key).unwrap();
    source
        .set_profile_display_name("A real superseding inventory label")
        .unwrap();
    source.prepare_account_group_fanout(channel).await.unwrap();
    let next = source.account_document_meta(&key).unwrap();
    assert!(
        (next.revision, &next.writer_device, &next.content_hash)
            > (first.revision, &first.writer_device, &first.content_hash)
    );
    let peer = receiver.identity.public();
    let account = source.account.public().ed25519_pub;
    let mut held = HeldInventoryHeaders::default();
    let first_task = held.record(peer.clone(), first.clone());
    let latest_task = held.record(peer.clone(), next.clone());
    assert!(held.holds(&peer, &account, &key, &first.version(), false));
    assert!(held.holds(&peer, &account, &key, &next.version(), false));
    drop(latest_task);
    assert!(
        held.holds(&peer, &account, &key, &first.version(), false),
        "latest retirement must not erase a live qualifying predecessor"
    );
    assert!(
        !held.holds(&peer, &account, &key, &next.version(), false),
        "a stale head cannot meet a newer floor"
    );
    assert!(!held.holds(
        &source.identity.public(),
        &account,
        &key,
        &first.version(),
        false
    ));
    assert!(!held.holds(&peer, &[0; 32], &key, &first.version(), false));
    let other = source
        .create_channel("Other real inventory", vec![])
        .await
        .unwrap();
    source.prepare_account_group_fanout(other).await.unwrap();
    let other_key = crate::node::AccountDocumentKey::GroupInventory {
        channel: hex::encode(other.as_bytes()),
        source_device: source.user_id(),
    };
    assert!(!held.holds(&peer, &account, &other_key, &first.version(), false));
    assert!(!held.holds(&peer, &account, &key, &first.version(), true));
    drop(first_task);
    assert!(!held.holds(&peer, &account, &key, &first.version(), false));
    let superseding_task = held.record(peer.clone(), next.clone());
    assert!(
        held.holds(&peer, &account, &key, &first.version(), false),
        "a live superseding signed head also withholds the first fresh floor"
    );
    drop(superseding_task);
    // Retired records are pruned, but an impossible number of live responses
    // invalidates the oracle rather than silently discarding a live witness.
    for _ in 0..65 {
        drop(held.record(peer.clone(), first.clone()));
    }
    assert_eq!(held.holders.len(), 1);
    let tasks: Vec<_> = (0..65)
        .map(|_| held.record(peer.clone(), first.clone()))
        .collect();
    assert_eq!(held.holders.len(), 64);
    assert!(held.overflowed);
    assert!(!held.holds(&peer, &account, &key, &first.version(), false));
    drop(tasks);
}

async fn mandatory_account_wake_case(hold_inventory: bool) {
    use futures_util::FutureExt;
    #[derive(Default)]
    struct InventoryWireObservation {
        key: Option<crate::node::AccountDocumentKey>,
        headers: usize,
        completes: usize,
        first_header_ms: Option<u128>,
        last_header_ms: Option<u128>,
        last_complete_ms: Option<u128>,
        held_headers: HeldInventoryHeaders,
        baseline: Option<crate::node::DocumentVersion>,
        held_version: Option<crate::node::DocumentVersion>,
    }
    struct ReleaseInventory(Arc<tokio::sync::Semaphore>);
    impl Drop for ReleaseInventory {
        fn drop(&mut self) {
            self.0.close();
        }
    }
    // Keep the synchronous SQL observer off the two independent protocol workers,
    // matching the production multithread runtime without changing either window.
    let (_dir, source, receiver) = sibling_nodes();
    for node in [&source, &receiver] {
        for category in [
            SyncCategory::History,
            SyncCategory::Attachments,
            SyncCategory::Profile,
            SyncCategory::Appearance,
            SyncCategory::Contacts,
        ] {
            node.set_device_sync_category(category, false).unwrap();
        }
    }
    let source_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let receiver_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, source_listener.local_addr().unwrap());
    sibling_peer(&source, &receiver, receiver_listener.local_addr().unwrap());
    let started = std::time::Instant::now();
    let phases = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let history_phases = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let publication_phases = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let inventory_wire = Arc::new(std::sync::Mutex::new(InventoryWireObservation::default()));
    let inventory_release = Arc::new(tokio::sync::Semaphore::new(0));
    let _release_inventory = ReleaseInventory(inventory_release.clone());
    let previous_session = source.account_session_test_hook.lock().unwrap().clone();
    *source.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let expected = receiver.identity.public();
        let own = source.user_id();
        let account_public = source.account.public().ed25519_pub;
        let observed = inventory_wire.clone();
        let release = inventory_release.clone();
        let previous = previous_session.clone();
        move |actual, frame| {
            let expected = expected.clone();
            let own = own.clone();
            let observed = observed.clone();
            let release = release.clone();
            let previous = previous.clone();
            Box::pin(async move {
                let mut held_task = None;
                if actual == expected {
                    let mut wire = observed.lock().unwrap();
                    match &frame {
                        AccountHistoryFrame::DocumentHeader { body } => {
                            if let Ok(meta) =
                                serde_json::from_slice::<crate::node::AccountDocumentMeta>(body)
                                && !meta.tombstone
                                && (!hold_inventory || meta.account_public == account_public)
                                && meta.writer_device == own
                                && matches!(&meta.key, crate::node::AccountDocumentKey::GroupInventory { source_device, .. } if *source_device == own)
                                && wire.key.as_ref().is_none_or(|key| *key == meta.key)
                            {
                                wire.key.get_or_insert(meta.key.clone());
                                wire.headers += 1;
                                let now = started.elapsed().as_millis();
                                wire.first_header_ms.get_or_insert(now);
                                wire.last_header_ms = Some(now);
                                if hold_inventory
                                    && wire.baseline.as_ref().is_some_and(|baseline| {
                                        (meta.revision, &meta.writer_device, &meta.content_hash)
                                            > (
                                                baseline.revision,
                                                &baseline.writer_device,
                                                &baseline.content_hash,
                                            )
                                    })
                                {
                                    wire.held_version = Some(meta.version());
                                    held_task =
                                        Some(wire.held_headers.record(actual.clone(), meta));
                                }
                            }
                        }
                        AccountHistoryFrame::DocumentsComplete { body }
                            if serde_json::from_slice::<serde_json::Value>(body)
                                .ok()
                                .is_some_and(|value| {
                                    value.get("domain").and_then(serde_json::Value::as_str)
                                        == Some("group_inventory")
                                }) =>
                        {
                            wire.completes += 1;
                            wire.last_complete_ms = Some(started.elapsed().as_millis());
                        }
                        _ => {}
                    }
                }
                if held_task.is_some() {
                    let _ = release.acquire().await;
                    drop(held_task);
                }
                if let Some(previous) = previous {
                    previous(actual, frame).await;
                }
            })
        }
    }));
    let mut appearance_enable_phases = Vec::new();
    // Optional categories are disabled. Record the authenticated mandatory
    // comparisons by direction, independently of the bounded diagnostic ring.
    let settled_scopes = Arc::new(std::sync::Mutex::new([[false; 2]; 2]));
    let mut previous_hooks = Vec::new();
    for (index, (node, peer)) in [(&source, &receiver), (&receiver, &source)]
        .into_iter()
        .enumerate()
    {
        let previous = node.account_client_test_hook.lock().unwrap().take();
        previous_hooks.push(previous.clone());
        let expected = peer.identity.public();
        let own = node.identity.public();
        let publication_phases = publication_phases.clone();
        let phases = phases.clone();
        let history_phases = history_phases.clone();
        let settled_scopes = settled_scopes.clone();
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |actual, phase| {
            if actual == own && phase.starts_with("inventory_publication_") {
                let mut publications = publication_phases.lock().unwrap();
                if publications.len() == 16 {
                    publications.pop_front();
                }
                publications.push_back((started.elapsed().as_millis(), index, phase.clone()));
            }
            if actual == expected {
                let scope = match phase.as_str() {
                    "document_scope_settled scope=Control" => Some(0),
                    "document_scope_settled scope=Directory" => Some(1),
                    _ => None,
                };
                if let Some(scope) = scope {
                    settled_scopes.lock().unwrap()[index][scope] = true;
                }
                let observed = if phase.starts_with("page_begin ")
                    || phase.starts_with("page_end ")
                    || phase.starts_with("document_scope_")
                    || phase.starts_with("custody_setup_exchange_")
                {
                    Some(phase.clone())
                } else if phase.starts_with("wake_received ") {
                    Some("wake_received".into())
                } else {
                    None
                };
                if let Some(observed) = observed {
                    let mut phases = phases.lock().unwrap();
                    if phases.len() == 64 {
                        phases.pop_front();
                    }
                    phases.push_back((started.elapsed().as_millis(), index, observed));
                }
                // Keep the actual preference transport separate from document
                // chatter so its bounded evidence survives a busy Directory lane.
                if phase.starts_with("history_begin ")
                    || phase.starts_with("history_end ")
                    || phase == "favorite_begin"
                    || phase.starts_with("favorite_end ")
                {
                    let mut history = history_phases.lock().unwrap();
                    if history.len() == 32 {
                        history.pop_front();
                    }
                    history.push_back((started.elapsed().as_millis(), index, phase.clone()));
                }
            }
            if let Some(previous) = &previous {
                previous(actual, phase);
            }
        }));
    }
    // Independent devices must not share a pair of workers: a blocking
    // publication on one can otherwise delay the other's socket retirement
    // and push Directory admission into a full five-second retry.
    use crate::node::test_support::IndependentPeerRuntime;
    let mut source_server = IndependentPeerRuntime::start_multithreaded_with(
        source.clone(),
        source_listener,
        Node::run_accept_loop_without_account_repair,
    )
    .await;
    let mut receiver_server = IndependentPeerRuntime::start_multithreaded_with(
        receiver.clone(),
        receiver_listener,
        Node::run_accept_loop_without_account_repair,
    )
    .await;
    source_server.launch();
    receiver_server.launch();
    let mut phase = "initial_reciprocal_documents";
    let mut mandatory = (false, false);
    let mut observed_channel = None;
    let mut source_inventory_key = None;
    let mut source_floor = None;
    let mut source_floor_ms = None;
    let mut receiver_head_ms = None;
    let mut baseline_inventory = None;
    let mut baseline_owner_control = None;
    let mut live_access = None;
    let outcome = std::panic::AssertUnwindSafe(async {
        // Cold reciprocal authentication/document setup is a prerequisite,
        // not part of either subsequent publication's wake observation.
        tokio::time::timeout(Duration::from_secs(30), async {
            // A startup wake can begin a new comparison before the other
            // direction settles. The peers and pre-trigger corpus are unchanged,
            // so a later refresh cannot erase an already completed comparison.
            while *settled_scopes.lock().unwrap() != [[true; 2]; 2] {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            if hold_inventory {
                phase = "negative_owner_precondition";
                let channel = source
                    .create_channel("Mandatory group", vec![])
                    .await
                    .unwrap();
                observed_channel = Some(channel);
                let key = crate::node::AccountDocumentKey::GroupInventory {
                    channel: hex::encode(channel.as_bytes()),
                    source_device: source.user_id(),
                };
                source_inventory_key = Some(key.clone());
                loop {
                    let current = group_inventory_version_for(&source, &key, "Mandatory group");
                    let received = group_inventory_version_for(&receiver, &key, "Mandatory group");
                    let owner = receiver
                        .account_group_access(channel)
                        .is_ok_and(|access| access.role == super::super::AccountGroupRole::Owner);
                    let control =
                        received_owner_control_head(&receiver, channel, &source.identity.public())
                            .unwrap_or_else(|_| {
                                panic!("baseline signed Owner control must remain readable")
                            });
                    if owner
                        && current.is_some()
                        && current == received
                        && control.as_ref().is_some_and(|head| {
                            current_signed_owner_grant_matches_source(
                                head,
                                head,
                                &receiver.account.public().ed25519_pub,
                            )
                        })
                    {
                        baseline_owner_control = control;
                        baseline_inventory = current;
                        // Arm only after real Owner access and this exact signed
                        // baseline were imported. Initial cold publication is free.
                        inventory_wire.lock().unwrap().baseline = baseline_inventory.clone();
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
        })
        .await?;
        // Start before the durable trigger; retain one common five-second
        // window through mandatory delivery and both optional-off assertions.
        tokio::time::timeout(Duration::from_secs(5), async {
            phase = if hold_inventory {
                "publish_fresh_inventory"
            } else {
                "create_channel"
            };
            let channel = if hold_inventory {
                // The normal local profile owner changes the inventory member
                // label, not group authority. The original durable preference
                // and history triggers below wake the ordinary publisher.
                source
                    .set_profile_display_name("Post-owner mandatory inventory")
                    .unwrap();
                observed_channel.unwrap()
            } else {
                let channel = source
                    .create_channel("Mandatory group", vec![])
                    .await
                    .unwrap();
                observed_channel = Some(channel);
                source_inventory_key = Some(crate::node::AccountDocumentKey::GroupInventory {
                    channel: hex::encode(channel.as_bytes()),
                    source_device: source.user_id(),
                });
                channel
            };
            source
                .set_account_preference(
                    SyncCategory::Appearance,
                    "theme".into(),
                    Some("dark".into()),
                )
                .unwrap();
            phase = "write_disabled_history";
            source
                .enqueue_to_account(&source.account_id(), b"optional history", None)
                .await
                .unwrap();
            phase = "mandatory_group_observation";
            loop {
                let key = source_inventory_key.as_ref().unwrap();
                // Capture the first actual signed source head inside this same
                // trigger window; later publication cannot move this floor.
                if source_floor.is_none() {
                    source_floor = group_inventory_snapshot_for(&source, key, "Mandatory group")
                        .filter(|(version, reference)| {
                            !hold_inventory
                                || baseline_inventory.as_ref().is_some_and(|baseline| {
                                    (
                                        version.revision,
                                        &version.writer_device,
                                        &version.content_hash,
                                    ) > (
                                        baseline.revision,
                                        &baseline.writer_device,
                                        &baseline.content_hash,
                                    ) && reference.members.iter().any(|member| {
                                        member.public == source.identity.public()
                                            && member.name.as_deref()
                                                == Some("Post-owner mandatory inventory")
                                    })
                                })
                        })
                        .map(|(version, _)| version);
                    if source_floor.is_some() {
                        source_floor_ms = Some(started.elapsed().as_millis());
                    }
                }
                let received = group_inventory_version_for(&receiver, key, "Mandatory group");
                if receiver_head_ms.is_none()
                    && received.as_ref().is_some_and(|version| {
                        !hold_inventory
                            || source_floor.as_ref().is_some_and(|floor| {
                                (
                                    version.revision,
                                    &version.writer_device,
                                    &version.content_hash,
                                ) >= (floor.revision, &floor.writer_device, &floor.content_hash)
                            })
                    })
                {
                    receiver_head_ms = Some(started.elapsed().as_millis());
                }
                let access = receiver
                    .account_group_access(channel)
                    .map(|access| (access.role, access.execution));
                mandatory.0 = access
                    .as_ref()
                    .is_ok_and(|(role, _)| *role == super::super::AccountGroupRole::Owner);
                live_access = Some(held_inventory_owner_state(&access));
                if hold_inventory {
                    assert!(
                        matches!(
                            live_access,
                            Some(
                                HeldInventoryOwnerState::Owner
                                    | HeldInventoryOwnerState::PendingStaleCursor
                                    | HeldInventoryOwnerState::PendingReconciling
                            )
                        ),
                        "Owner control observation rejected: {live_access:?}"
                    );
                }
                mandatory.1 =
                    source_floor
                        .as_ref()
                        .zip(received.as_ref())
                        .is_some_and(|(floor, version)| {
                            (
                                version.revision,
                                &version.writer_device,
                                &version.content_hash,
                            ) >= (floor.revision, &floor.writer_device, &floor.content_hash)
                        });
                if mandatory.0 && mandatory.1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(
                receiver
                    .account_preferences(SyncCategory::Appearance)
                    .is_empty()
            );
            assert!(
                receiver
                    .account_history(&receiver.account_id(), 10)
                    .unwrap()
                    .is_empty()
            );
        })
        .await?;
        // Policy enable is a distinct trigger. Its observation starts before
        // either local policy change and still proves History remains disabled.
        tokio::time::timeout(Duration::from_secs(5), async {
            phase = "appearance_enable_and_observation";
            for (index, node) in [&source, &receiver].into_iter().enumerate() {
                let before_revision = node.device_sync_policy_snapshot().1;
                appearance_enable_phases.push((index, started.elapsed().as_millis(), None, false));
                let result = node.set_device_sync_category(SyncCategory::Appearance, true);
                let observation = appearance_enable_phases.last_mut().unwrap();
                observation.2 = Some(started.elapsed().as_millis());
                observation.3 = node.device_sync_policy_snapshot().1 != before_revision;
                result.unwrap();
            }
            loop {
                if receiver
                    .account_preferences(SyncCategory::Appearance)
                    .iter()
                    .any(|record| record.value.as_deref() == Some("dark"))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(
                receiver
                    .account_history(&receiver.account_id(), 10)
                    .unwrap()
                    .is_empty()
            );
        })
        .await
    })
    .catch_unwind()
    .await;
    // Snapshot the negative qualification while the real header is still held.
    let (exact_header_held, held_header_components) = {
        let wire = inventory_wire.lock().unwrap();
        let released = inventory_release.is_closed();
        let live = wire
            .held_headers
            .holders
            .iter()
            .filter(|(_, _, task)| task.strong_count() > 0)
            .count();
        let qualified = source_inventory_key
            .as_ref()
            .zip(source_floor.as_ref())
            .map_or(0, |(key, floor)| {
                wire.held_headers.qualifying_live_count(
                    &receiver.identity.public(),
                    &source.account.public().ed25519_pub,
                    key,
                    floor,
                )
            });
        let held = source_inventory_key
            .as_ref()
            .zip(source_floor.as_ref())
            .is_some_and(|(key, floor)| {
                wire.held_headers.holds(
                    &receiver.identity.public(),
                    &source.account.public().ed25519_pub,
                    key,
                    floor,
                    released,
                )
            });
        (
            held,
            (!released, !wire.held_headers.overflowed, live, qualified),
        )
    };
    let retained_owner_control = if hold_inventory {
        observed_channel
            .map(|group| received_owner_control_head(&receiver, group, &source.identity.public()))
    } else {
        None
    };
    let retained_owner_valid = retained_owner_control.as_ref().is_some_and(|result| {
        result
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .zip(baseline_owner_control.as_ref())
            .is_some_and(|(current, baseline)| {
                current_signed_owner_grant_matches_source(
                    current,
                    baseline,
                    &receiver.account.public().ed25519_pub,
                )
            })
    });
    let owner_grant_checks = retained_owner_control.as_ref().and_then(|result| {
        result
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .zip(baseline_owner_control.as_ref())
            .map(|(current, baseline)| {
                use crate::node::AccountGroupRole;
                let account = receiver.account.public().ed25519_pub;
                [
                    current.valid(&account),
                    baseline.valid(&account),
                    current.revision >= baseline.revision,
                    current.group == baseline.group,
                    current.proof.public() == baseline.proof.public(),
                    current.proof.account_id() == baseline.proof.account_id(),
                    !current.access.unavailable,
                    !baseline.access.unavailable,
                    current.access.source.role == AccountGroupRole::Owner,
                    current.access.observation.role == AccountGroupRole::Owner,
                    baseline.access.source.role == AccountGroupRole::Owner,
                    baseline.access.observation.role == AccountGroupRole::Owner,
                    current.access.source.lifetime == baseline.access.source.lifetime,
                    current.access.observation.owner == baseline.access.observation.owner,
                    current
                        .access
                        .owner_proof
                        .as_ref()
                        .map(|proof| (proof.public(), proof.account_id()))
                        == baseline
                            .access
                            .owner_proof
                            .as_ref()
                            .map(|proof| (proof.public(), proof.account_id())),
                ]
            })
    });
    let receiver_baseline_retained = source_inventory_key.as_ref().is_some_and(|key| {
        receiver
            .account_document_meta(key)
            .is_some_and(|meta| !meta.tombstone && Some(meta.version()) == baseline_inventory)
    });
    if outcome.as_ref().is_ok_and(Result::is_err) {
        let statuses = [(&source, &receiver), (&receiver, &source)].map(|(node, peer)| {
            node.device_sync_status()
                .into_iter()
                .find(|status| status.device_id == peer.user_id())
                .map(|status| {
                    (
                        status.phase,
                        status.document_phase,
                        status.document_error.is_some(),
                        status.document_requires_upgrade,
                    )
                })
        });
        let book_present = observed_channel
            .is_some_and(|channel| receiver.channels.lock().unwrap().state(&channel).is_some());
        let source_meta_present = source_inventory_key.as_ref().is_some_and(|key| {
            source
                .account_document_meta(key)
                .is_some_and(|meta| !meta.tombstone)
        });
        let receiver_meta_present = source_inventory_key.as_ref().is_some_and(|key| {
            receiver
                .account_document_meta(key)
                .is_some_and(|meta| !meta.tombstone)
        });
        let canonical_reference_present = observed_channel.is_some_and(|channel| {
            receiver
                .group_inventory_references()
                .contains_key(&hex::encode(channel.as_bytes()))
        });
        let source_floor_present = source_floor.is_some();
        let phases = phases.lock().unwrap().clone();
        let history_phases = history_phases.lock().unwrap().clone();
        let publication_phases = publication_phases.lock().unwrap().clone();
        let inventory_wire = {
            let wire = inventory_wire.lock().unwrap();
            (
                wire.headers,
                wire.completes,
                wire.first_header_ms,
                wire.last_header_ms,
                wire.last_complete_ms,
                exact_header_held,
                held_header_components,
                wire.baseline.clone(),
                wire.held_version.clone(),
            )
        };
        eprintln!(
            "mandatory wake boundary phase={phase} elapsed_ms={} mandatory(access,inventory)={mandatory:?} live_access={live_access:?} retained_signed_owner={retained_owner_valid} owner_grant_checks={owner_grant_checks:?} book_present={book_present} source_meta_present={source_meta_present} source_floor_present={source_floor_present} receiver_meta_present={receiver_meta_present} canonical_reference_present={canonical_reference_present} statuses(history,documents,error,upgrade)={statuses:?} phases={phases:?} appearance_enable(index,begin_ms,end_ms,revision_changed)={appearance_enable_phases:?} history_phases={history_phases:?} publication_phases={publication_phases:?} source_floor_ms={source_floor_ms:?} receiver_head_ms={receiver_head_ms:?} inventory_wire(headers,completes,first_header_ms,last_header_ms,last_complete_ms,held_exact,(armed,bounded,live,qualifying),baseline,held_version)={inventory_wire:?}",
            started.elapsed().as_millis()
        );
    }
    inventory_release.close();
    source.runtime_work.close();
    receiver.runtime_work.close();
    let drained = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(source_server.stop(), receiver_server.stop());
    })
    .await;
    *source.account_session_test_hook.lock().unwrap() = previous_session;
    for (node, previous) in [&source, &receiver].into_iter().zip(previous_hooks) {
        *node.account_client_test_hook.lock().unwrap() = previous;
    }
    drained
        .expect("mandatory wake fixture must drain admitted storage work before profile removal");
    let outcome = outcome.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    if hold_inventory {
        assert!(
            outcome.is_err(),
            "held fresh inventory must fail the original five-second observation"
        );
        assert_eq!(phase, "mandatory_group_observation");
        assert!(
            !matches!(retained_owner_control, Some(Err(_))),
            "held-cutoff signed Owner control read failed"
        );
        assert!(
            retained_owner_valid,
            "the received signed binding-compatible Owner grant must remain while fresh inventory is held"
        );
        assert!(
            matches!(
                live_access,
                Some(
                    HeldInventoryOwnerState::Owner
                        | HeldInventoryOwnerState::PendingStaleCursor
                        | HeldInventoryOwnerState::PendingReconciling
                )
            ),
            "only explicit transient projection readiness may accompany the retained Owner grant"
        );
        assert!(
            source_floor.is_some(),
            "the signed source inventory floor must exist"
        );
        assert!(
            exact_header_held,
            "the exact new source inventory header must remain held at timeout"
        );
        assert!(
            receiver_baseline_retained && !mandatory.1,
            "the real baseline must remain while the newer canonical inventory is held"
        );
        assert!(
            appearance_enable_phases.is_empty(),
            "the second policy trigger must not have started"
        );
    } else {
        outcome.expect("mandatory account controls wake before periodic repair while optional content obeys its category policy");
    }
}

#[tokio::test(start_paused = true)]
async fn account_wake_admits_the_initial_revision_before_the_first_timer_turn() {
    let (_dir, source, receiver) = sibling_nodes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&source, &receiver, listener.local_addr().unwrap());
    // Start between timer ticks. Other cold document owners can be ready on
    // their very first poll and compete for all four sockets on this route.
    tokio::time::advance(Duration::from_micros(500)).await;
    assert!(futures_util::poll!(Box::pin(source.runtime_work.drain())).is_ready());
    let mut worker = Box::pin(source.clone().run_account_wake_loop());
    assert!(futures_util::poll!(worker.as_mut()).is_pending());
    // No yield or clock advance here. The actual sender owns the permit.
    assert!(
        futures_util::poll!(Box::pin(source.runtime_work.drain())).is_pending(),
        "the first poll must admit the existing startup Wake"
    );
    drop(worker);
    tokio::time::timeout(Duration::from_secs(1), source.runtime_work.drain())
        .await
        .expect("cancelling the publisher retires the queued sender");
}

#[tokio::test]
async fn account_wake_reclaims_a_peer_slot_without_a_new_publication() {
    let (_dir, source, receiver) = sibling_nodes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&source, &receiver, listener.local_addr().unwrap());
    let expected = source.account_wake_token_for_test();
    let mut occupied: Vec<_> = (0..4)
        .map(|_| source.sessions.peer_socket(&peer.public, false).unwrap())
        .collect();
    let before = source.sessions.test_capacity_snapshot();
    let attempted = Arc::new(tokio::sync::Notify::new());
    *source.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let attempted = attempted.clone();
        move |_, phase| {
            if phase == "wake_peer_capacity" {
                attempted.notify_one();
            }
        }
    }));
    tokio::time::timeout(Duration::from_secs(5), async {
        let sending = source.send_account_wake(&peer, expected.1);
        tokio::pin!(sending);
        tokio::select! {
            biased;
            _ = &mut sending => panic!("the Wake finished while all four peer slots were held"),
            _ = attempted.notified() => {}
        }
        assert_eq!(source.sessions.test_capacity_snapshot(), before);
        drop(occupied.pop());
        let receive = async {
            let (mut channel, version, frame) =
                accept_account_test_request(&listener, &receiver).await;
            let AccountHistoryFrame::Wake {
                account_id,
                epoch,
                revision,
            } = frame
            else {
                panic!("expected the original Wake");
            };
            assert!((epoch, revision) == expected);
            assert!(
                receiver
                    .serve_account_wake(&mut channel, version, &account_id, epoch, revision)
                    .await
            );
        };
        let (sent, ()) = tokio::join!(sending, receive);
        sent.expect("the same revision must receive its authenticated WakeAck");
    })
    .await
    .expect("one matching release must suffice within the original exchange budget");
    assert!(receiver.received_wake_for_test(&source, expected));
}

#[tokio::test]
async fn account_wake_gate_precedes_commit_and_ack_on_both_transports() {
    for one_shot in [false, true] {
        for revoke in [false, true] {
            let (dir, source, receiver) = sibling_nodes();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let peer = sibling_peer(&source, &receiver, listener.local_addr().unwrap());
            if one_shot {
                // A recent rejected session probe selects a direct V2 Wake.
                source
                    .sessions
                    .note_account_unsupported(source.peer_endpoint_key(peer.addr, &peer.public));
            }
            let expected = source.account_wake_token_for_test();
            let sender = source.identity.public();
            let (entered, held) = tokio::sync::oneshot::channel();
            let (release, resume) = tokio::sync::oneshot::channel();
            let gate = std::sync::Mutex::new(Some((entered, resume)));
            *receiver.account_session_test_hook.lock().unwrap() =
                Some(Arc::new(move |peer, frame| {
                    assert!(peer == sender);
                    assert!(matches!(
                        frame,
                        AccountHistoryFrame::Wake { epoch, revision, .. }
                            if (epoch, revision) == expected
                    ));
                    let (entered, resume) = gate.lock().unwrap().take().expect("one gate per Wake");
                    Box::pin(async move {
                        entered.send(()).unwrap();
                        resume.await.unwrap();
                    })
                }));
            let serve = async {
                let (stream, _) = listener.accept().await.unwrap();
                let channel = receiver.privacy_accept(stream).await.unwrap();
                receiver.serve_connection(channel).await;
            };
            let send = async {
                let mut channel = source
                    .begin_account_exchange(
                        &peer,
                        AccountSyncVersion::V2,
                        AccountHistoryFrame::Wake {
                            account_id: source.account_id(),
                            epoch: expected.0,
                            revision: expected.1,
                        },
                    )
                    .await
                    .unwrap();
                assert_eq!(channel.reusable(), !one_shot);
                let reply = channel.recv();
                tokio::pin!(reply);
                tokio::select! {
                    result = &mut reply => panic!("Wake bypassed the receiver gate (one_shot={one_shot}, reply={})", result.is_ok()),
                    result = held => result.unwrap(),
                }
                assert!(!receiver.received_wake_for_test(&source, expected));
                assert!(futures_util::poll!(&mut reply).is_pending());
                if revoke {
                    let empty = crate::node::account_devices::AccountDevices::open(
                        &dir.path().join("unlinked.log"),
                        "pw",
                        &receiver.account_id(),
                    )
                    .unwrap();
                    let _guard = receiver
                        .privacy
                        .gate
                        .try_write()
                        .expect("gate cannot retain privacy admission");
                    *receiver.account_devices.lock().unwrap() = empty;
                }
                release.send(()).unwrap();
                let result = reply.await;
                if revoke {
                    assert!(result.is_err(), "a retired sibling cannot receive an ack");
                } else {
                    assert!(matches!(
                        AccountHistoryFrame::decode_versioned(&result.unwrap()),
                        Some((AccountSyncVersion::V2, AccountHistoryFrame::WakeAck { epoch, revision }))
                            if (epoch, revision) == expected
                    ));
                }
                assert_eq!(receiver.received_wake_for_test(&source, expected), !revoke);
            };
            let exchange = async { tokio::join!(serve, send) };
            tokio::time::timeout(Duration::from_secs(5), Box::pin(exchange))
                .await
                .expect("the original Wake and its receiver must retire together");
        }
    }
}

#[tokio::test]
async fn legacy_wake_shares_one_peer_wait_with_the_rejected_session_probe() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    for spend_before_probe in [false, true] {
        let (_dir, source, legacy) = sibling_nodes();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = sibling_peer(&source, &legacy, listener.local_addr().unwrap());
        let expected = source.account_wake_token_for_test();
        let waits = Arc::new(AtomicUsize::new(0));
        let waiting = Arc::new(tokio::sync::Notify::new());
        let (tx, rx) = tokio::sync::oneshot::channel();
        let tx = std::sync::Mutex::new(Some(tx));
        *source.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let owner = Arc::downgrade(&source);
            let waits = waits.clone();
            let waiting = waiting.clone();
            move |public, phase| {
                if phase == "wake_peer_capacity" {
                    waits.fetch_add(1, Ordering::SeqCst);
                    waiting.notify_one();
                }
                // Occupy the released probe slot before the permitted legacy dial.
                if phase == "session_checkout_begin fresh=true"
                    && let Some(tx) = tx.lock().unwrap().take()
                {
                    let node = owner.upgrade().unwrap();
                    assert!(
                        tx.send(node.sessions.peer_socket(&public, false).unwrap())
                            .is_ok()
                    );
                }
            }
        }));
        let _occupied: Vec<_> = (0..3)
            .map(|_| source.sessions.peer_socket(&peer.public, false).unwrap())
            .collect();
        let initial =
            spend_before_probe.then(|| source.sessions.peer_socket(&peer.public, false).unwrap());
        tokio::time::timeout(Duration::from_secs(5), async {
            let send = source.send_account_wake(&peer, expected.1);
            let serve = async {
                if let Some(slot) = initial {
                    waiting.notified().await;
                    drop(slot);
                }
                let (stream, _) = listener.accept().await.unwrap();
                let mut probe = legacy.privacy_accept(stream).await.unwrap();
                let bytes = probe.recv().await.unwrap();
                let (version, frame) = AccountHistoryFrame::decode_versioned(&bytes).unwrap();
                assert_eq!(version, AccountSyncVersion::V2);
                let AccountHistoryFrame::SessionRequest { request, .. } = frame else {
                    panic!("expected the initial session probe");
                };
                assert!(matches!(
                    request.into_frame(),
                    AccountHistoryFrame::Wake { epoch, revision, .. } if (epoch, revision) == expected
                ));
                drop(probe);
                let slot = rx.await.unwrap();
                if spend_before_probe {
                    return Some(slot);
                }
                waiting.notified().await;
                drop(slot);
                let (stream, _) = listener.accept().await.unwrap();
                let mut io = legacy.privacy_accept(stream).await.unwrap();
                let bytes = io.recv().await.unwrap();
                let (version, frame) = AccountHistoryFrame::decode_versioned(&bytes).unwrap();
                assert_eq!(version, AccountSyncVersion::V2);
                assert!(matches!(
                    frame,
                    AccountHistoryFrame::Wake { epoch, revision, .. } if (epoch, revision) == expected
                ));
                // Like the frozen peer, close the unsupported Wake without an ack.
                None
            };
            let (result, _held_through_denial) = tokio::join!(send, serve);
            assert_eq!(waits.load(Ordering::SeqCst), 1);
            let error = result.unwrap_err();
            assert_eq!(local_sync_capacity_busy(&error), spend_before_probe);
        })
        .await
        .expect("one negotiation deadline covers the probe and the permitted legacy request");
    }
}

#[tokio::test(start_paused = true)]
async fn account_wake_stops_after_one_saturated_peer_wait() {
    let (_dir, source, receiver) = sibling_nodes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&source, &receiver, listener.local_addr().unwrap());
    let _occupied: Vec<_> = (0..4)
        .map(|_| source.sessions.peer_socket(&peer.public, false).unwrap())
        .collect();
    let before = source.sessions.test_capacity_snapshot();
    let started = tokio::time::Instant::now();
    let error = source.send_account_wake(&peer, 1).await.unwrap_err();
    assert!(local_sync_capacity_busy(&error));
    assert!((Duration::from_secs(2)..Duration::from_secs(3)).contains(&started.elapsed()));
    assert_eq!(source.sessions.test_capacity_snapshot(), before);
}

#[tokio::test]
async fn account_wake_failed_route_cooldown_does_not_suppress_a_new_endpoint() {
    use tokio::net::TcpListener;
    let (_dir, local, remote) = sibling_nodes();
    let old_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&local, &remote, old_listener.local_addr().unwrap());
    let old_remote = remote.clone();
    let old_server = tokio::spawn(async move {
        let (stream, _) = old_listener.accept().await.unwrap();
        let mut io = old_remote.privacy_accept(stream).await.unwrap();
        io.recv().await.unwrap();
        // Legacy endpoint closes on the appended optional request tag.
    });
    let worker = tokio::spawn(local.clone().run_account_wake_loop());
    tokio::time::timeout(Duration::from_secs(2), old_server)
        .await
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let new_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&local, &remote, new_listener.local_addr().unwrap());
    let outcome = tokio::time::timeout(Duration::from_secs(2), async {
        let (mut io, version, frame) = accept_account_test_request(&new_listener, &remote).await;
        let AccountHistoryFrame::Wake {
            account_id,
            epoch,
            revision,
        } = frame
        else {
            panic!("expected wake request");
        };
        remote
            .serve_account_wake(&mut io, version, &account_id, epoch, revision)
            .await;
    })
    .await;
    worker.abort();
    let _ = worker.await;
    outcome.expect("a changed authenticated route bypasses the old endpoint's capability cooldown");
}

#[tokio::test]
async fn linked_account_profile_keeps_one_nickname_bio_and_avatar_over_loopback() {
    use crate::node::test_support::IndependentPeerRuntime;
    use futures_util::FutureExt;

    let (directory, source, joining) = sibling_nodes();
    let source_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let joining_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let to_source = sibling_peer(&joining, &source, source_listener.local_addr().unwrap());
    let to_joining = sibling_peer(&source, &joining, joining_listener.local_addr().unwrap());
    for (node, path, port) in [
        (&source, "source", to_source.addr.port()),
        (&joining, "receiver", to_joining.addr.port()),
    ] {
        node.configure_privacy(
            &directory.path().join(path),
            "pw",
            &node.signed_announce("source", port),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
    }
    let mut source_host =
        IndependentPeerRuntime::start_multithreaded(source.clone(), source_listener).await;
    let mut joining_host =
        IndependentPeerRuntime::start_multithreaded(joining.clone(), joining_listener).await;
    source_host.launch();
    joining_host.launch();
    let result = std::panic::AssertUnwindSafe(async {
        // Establish the two live account hosts before measuring profile edits.
        // Leave all production traffic and the five-second delivery bounds intact.
        tokio::time::timeout(Duration::from_secs(30), async {
            while ![(&source, &joining), (&joining, &source)]
                .iter()
                .all(|(node, peer)| {
                    node.device_sync_status().iter().any(|status| {
                        status.device_id == peer.user_id()
                            && status.document_phase == SyncPhase::UpToDate
                    })
                })
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("both linked hosts must finish authenticated document setup");
        source
            .save_account_profile_if(
                "Kept nickname".into(),
                "Personal signature".into(),
                |commit| commit(),
            )
            .await
            .unwrap();
        source
            .set_avatar(Some(b"account-avatar".to_vec()))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if joining.account_profile(&source.account_id()).unwrap()
                    == source.account_profile(&source.account_id()).unwrap()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("joining device receives the complete signed account profile");
        joining
            .set_account_display_name("Edited from joined device")
            .unwrap();
        let conversation = joining
            .prepare_current_profile_delivery(&to_source)
            .unwrap()
            .unwrap();
        joining
            .deliver_direct(&to_source, conversation)
            .await
            .unwrap();
        let card = joining
            .account_profile(&joining.account_id())
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while source
                .account_profile(&source.account_id())
                .unwrap()
                .as_ref()
                != Some(&card)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("nickname edit converges back to the kept account device");
        assert_eq!(card.display_name, "Edited from joined device");
        assert_eq!(card.bio, "Personal signature");
        assert_eq!(card.avatar, Some(b"account-avatar".to_vec()));
        assert_eq!(card.created_at_ms, source.account.created_at_ms());
        assert!(card.verify());
        // The original device also publishes exactly the accepted account claim.
        let conversation = source
            .prepare_current_profile_delivery(&to_joining)
            .unwrap()
            .unwrap();
        source
            .deliver_direct(&to_joining, conversation)
            .await
            .unwrap();
        assert_eq!(
            source.account_profile(&source.account_id()).unwrap(),
            joining.account_profile(&joining.account_id()).unwrap()
        );
    })
    .catch_unwind()
    .await;
    tokio::join!(source_host.stop(), joining_host.stop());
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[tokio::test]
async fn account_history_wake_during_active_page_retains_an_immediate_follow_up() {
    use tokio::net::TcpListener;
    let (_dir, source, receiver) = sibling_nodes();
    let source_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wake_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&source, &receiver, wake_listener.local_addr().unwrap());
    sibling_peer(&receiver, &source, source_listener.local_addr().unwrap());
    let (started, first_started) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let serving = source.clone();
    let source_server = tokio::spawn(async move {
        // Freeze a completed empty snapshot while a new local message arrives.
        let (mut io, bytes) = accept_legacy_account_request(&source_listener, &serving).await;
        let (version, AccountHistoryFrame::Request { .. }) =
            AccountHistoryFrame::decode_versioned(&bytes).unwrap()
        else {
            panic!("expected first history request");
        };
        started.send(()).unwrap();
        released.await.unwrap();
        send_frame(
            &mut io,
            version,
            &AccountHistoryFrame::Complete {
                next_cursor: None,
                digest: archive::empty_history_digest(),
            },
        )
        .await
        .unwrap();
        drop(io);
        let (mut io, bytes) = accept_legacy_account_request(&source_listener, &serving).await;
        let (
            version,
            AccountHistoryFrame::Request {
                account_id,
                cursor,
                known_digest,
                wanted,
                ..
            },
        ) = AccountHistoryFrame::decode_versioned(&bytes).unwrap()
        else {
            panic!("expected follow-up history request");
        };
        serving
            .serve_account_history(&mut io, version, &account_id, cursor, known_digest, wanted)
            .await;
    });
    let waking = receiver.clone();
    let wake_server = tokio::spawn(async move {
        let (mut io, version, request) = accept_account_test_request(&wake_listener, &waking).await;
        let AccountHistoryFrame::Wake {
            account_id,
            epoch,
            revision,
        } = request
        else {
            panic!("expected authenticated wake");
        };
        assert!(
            waking
                .serve_account_wake(&mut io, version, &account_id, epoch, revision)
                .await
        );
    });
    let worker = tokio::spawn(receiver.clone().run_account_history_loop());
    first_started.await.unwrap();
    source
        .enqueue_to_account(
            &source.account_id(),
            b"saved while an old page is in flight",
            None,
        )
        .await
        .unwrap();
    let accepted = std::time::Instant::now();
    source.send_account_wake(&peer, 9).await.unwrap();
    wake_server.await.unwrap();
    // Keep the old page in flight until the scheduled wake has had a worker turn.
    tokio::time::sleep(Duration::from_millis(20)).await;
    release.send(()).unwrap();
    let outcome = tokio::time::timeout(RETRY_INTERVAL / 2, async {
        loop {
            if receiver
                .account_history(&receiver.account_id(), 10)
                .unwrap()
                .iter()
                .any(|row| row.text == b"saved while an old page is in flight")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    eprintln!(
        "saved-message wake-during-page latency: {:?}",
        accepted.elapsed()
    );
    worker.abort();
    source_server.abort();
    let _ = worker.await;
    let _ = source_server.await;
    outcome.expect("an authenticated wake during an old page must schedule another pull before periodic repair");
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryAfterFavorites {
    Wake,
    Continuation,
    Idle,
    FailedHistory,
    TimedOutHistory,
}

impl HistoryAfterFavorites {
    fn fails_history(self) -> bool {
        matches!(self, Self::FailedHistory | Self::TimedOutHistory)
    }
}

async fn history_progress_after_held_favorites(case: HistoryAfterFavorites, fail_favorites: bool) {
    use futures_util::FutureExt;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::net::TcpListener;

    let (dir, source, receiver) = sibling_nodes();
    let source_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wake_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wake_peer = sibling_peer(&source, &receiver, wake_listener.local_addr().unwrap());
    if case == HistoryAfterFavorites::TimedOutHistory {
        reusable_sibling_peer(
            dir.path(),
            &receiver,
            &source,
            source_listener.local_addr().unwrap(),
        );
    } else {
        sibling_peer(&receiver, &source, source_listener.local_addr().unwrap());
    }
    let history_requests = Arc::new(AtomicUsize::new(0));
    let (favorite_started, favorite_waiting) = tokio::sync::oneshot::channel();
    let (release_favorite, favorite_released) = tokio::sync::oneshot::channel();
    let serving = source.clone();
    let requests = history_requests.clone();
    let source_server = tokio::spawn(async move {
        let mut favorite_started = Some(favorite_started);
        let mut favorite_released = Some(favorite_released);
        let mut favorites = 0;
        let mut held = tokio::task::JoinSet::new();
        loop {
            let (mut io, version, frame) = if case == HistoryAfterFavorites::TimedOutHistory {
                let (stream, _) = source_listener.accept().await.unwrap();
                let mut io = serving.privacy_accept(stream).await.unwrap();
                let bytes = io.recv().await.unwrap();
                let (version, frame) = AccountHistoryFrame::decode_versioned(&bytes).unwrap();
                let (request_id, frame) = match frame {
                    AccountHistoryFrame::SessionRequest {
                        request_id,
                        request,
                    } => (Some(request_id), request.into_frame()),
                    frame => (None, frame),
                };
                if matches!(frame, AccountHistoryFrame::Request { .. })
                    && requests.load(Ordering::SeqCst) == 2
                {
                    assert!(
                        request_id.is_some(),
                        "third history must own a negotiated request"
                    );
                    requests.fetch_add(1, Ordering::SeqCst);
                    // Own the actual stalled negotiation until the client's
                    // five-second deadline retires its transport. Other lanes
                    // remain served by the listener throughout the hold.
                    held.spawn(async move {
                        let closed = tokio::time::timeout(Duration::from_secs(8), io.recv()).await;
                        assert!(
                            matches!(closed, Ok(Err(_))),
                            "timed-out negotiation must close its channel"
                        );
                    });
                    continue;
                }
                if let Some(request_id) = request_id {
                    send_frame(
                        &mut io,
                        version,
                        &AccountHistoryFrame::SessionReady { request_id },
                    )
                    .await
                    .unwrap();
                }
                (io, version, frame)
            } else {
                accept_account_test_request(&source_listener, &serving).await
            };
            while let Some(result) = held.try_join_next() {
                result.unwrap();
            }
            match frame {
                AccountHistoryFrame::Request {
                    account_id,
                    cursor,
                    known_digest,
                    wanted,
                    ..
                } => {
                    let request = requests.fetch_add(1, Ordering::SeqCst) + 1;
                    if request == 1 || (request == 2 && case != HistoryAfterFavorites::Continuation)
                    {
                        // First warm the supported favorites path. The second
                        // snapshot predates the message published during favorites.
                        send_frame(
                            &mut io,
                            version,
                            &AccountHistoryFrame::Complete {
                                next_cursor: None,
                                digest: archive::empty_history_digest(),
                            },
                        )
                        .await
                        .unwrap();
                    } else if request == 3 && case == HistoryAfterFavorites::FailedHistory {
                        // Real authenticated EOF after supported favorites failed.
                        // The next request will recover through the same listener.
                    } else {
                        assert!(
                            serving
                                .serve_account_history(
                                    &mut io,
                                    version,
                                    &account_id,
                                    cursor,
                                    known_digest,
                                    wanted,
                                )
                                .await
                        );
                    }
                }
                AccountHistoryFrame::FavoritesRequest { .. } => {
                    favorites += 1;
                    let digest = serving.favorites.lock().unwrap().digest();
                    if favorites == 2 {
                        favorite_started.take().unwrap().send(()).unwrap();
                        let release = favorite_released.take().unwrap();
                        // Keep accepting other lanes while this authenticated
                        // one-shot response is paused. Closing it after support
                        // was established models a transient transport failure.
                        held.spawn(async move {
                            release.await.unwrap();
                            if !fail_favorites {
                                send_frame(
                                    &mut io,
                                    version,
                                    &AccountHistoryFrame::FavoritesComplete { next: None, digest },
                                )
                                .await
                                .unwrap();
                            }
                        });
                    } else {
                        send_frame(
                            &mut io,
                            version,
                            &AccountHistoryFrame::FavoritesComplete { next: None, digest },
                        )
                        .await
                        .unwrap();
                    }
                }
                // Like the legacy history fixture, this endpoint deliberately
                // closes optional document probes. They cannot generate a
                // successful import or another data-change wake in this test.
                AccountHistoryFrame::DocumentsRequest { .. } => {}
                _ => panic!("unexpected request in history/favorites fixture"),
            }
        }
    });

    let (history_failed, history_failure) = tokio::sync::oneshot::channel();
    let history_failed = std::sync::Mutex::new(Some(history_failed));
    let failed_requests = history_requests.clone();
    let wake_seen = Arc::new(AtomicBool::new(false));
    let (refresh_observed, refresh_ready) = tokio::sync::oneshot::channel();
    let refresh_observed = Arc::new(std::sync::Mutex::new(Some(refresh_observed)));
    let observed = refresh_observed.clone();
    let expected_source = source.identity.public();
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, phase| {
        if peer != expected_source {
            return;
        }
        if case.fails_history()
            && phase.starts_with("history_end outcome=")
            && phase != "history_end outcome=ok"
            && failed_requests.load(Ordering::SeqCst) == 3
            && let Some(failed) = history_failed.lock().unwrap().take()
        {
            let expected = if case == HistoryAfterFavorites::TimedOutHistory {
                "history_end outcome=negotiation_timeout"
            } else {
                "history_end outcome=transport"
            };
            assert_eq!(
                phase, expected,
                "fixture must witness its exact remote failure"
            );
            let _ = failed.send(std::time::Instant::now());
        }
        if phase == "wake_received revision=9" {
            wake_seen.store(true, Ordering::SeqCst);
        }
        if phase.starts_with("control_refresh ")
            && wake_seen.load(Ordering::SeqCst)
            && let Some(observed) = observed.lock().unwrap().take()
        {
            // This enqueue-all pass inserts pending_refresh for the active
            // history worker before its next await, so no sleep is needed.
            let _ = observed.send(());
        }
    }));
    let waking = receiver.clone();
    let wake_server = tokio::spawn(async move {
        let (mut io, version, frame) = accept_account_test_request(&wake_listener, &waking).await;
        let AccountHistoryFrame::Wake {
            account_id,
            epoch,
            revision,
        } = frame
        else {
            panic!("expected authenticated wake");
        };
        assert!(
            waking
                .serve_account_wake(&mut io, version, &account_id, epoch, revision)
                .await
        );
    });
    // No worker exists yet. Replace any setup notification with one explicit
    // warmup turn. Periodic repair is absent, so it cannot rescue lost work.
    let _ = receiver.account_sync_notify.notified().now_or_never();
    receiver.account_sync_notify.notify_one();
    let worker = tokio::spawn(receiver.clone().run_account_history_loop_with_tick(None));
    // Bootstrap has its own watchdog. The latency assertion starts only after
    // support, the held response, and any authenticated wake are coordinated.
    let preparation = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if receiver.device_sync_status().iter().any(|status| {
                status.device_id == source.user_id() && status.phase == SyncPhase::UpToDate
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(history_requests.load(Ordering::SeqCst), 1);
        let expected_messages = if case == HistoryAfterFavorites::Continuation {
            for index in 0..=RECORDS_PER_PAGE {
                source
                    .enqueue_to_account(
                        &source.account_id(),
                        format!("history-{index}").as_bytes(),
                        None,
                    )
                    .await
                    .unwrap();
            }
            RECORDS_PER_PAGE + 1
        } else {
            1
        };
        // This is an explicit source hint, distinct from a local publication.
        receiver.request_sibling_pull(&source.identity.public());
        favorite_waiting.await.unwrap();
        assert_eq!(history_requests.load(Ordering::SeqCst), 2);
        if case == HistoryAfterFavorites::Wake || case.fails_history() {
            source
                .enqueue_to_account(
                    &source.account_id(),
                    b"saved while favorites is in flight",
                    None,
                )
                .await
                .unwrap();
            source.send_account_wake(&wake_peer, 9).await.unwrap();
            refresh_ready.await.unwrap();
        } else if case == HistoryAfterFavorites::Continuation {
            assert_eq!(
                receiver
                    .account_history(&receiver.account_id(), 100)
                    .unwrap()
                    .len(),
                RECORDS_PER_PAGE
            );
        }
        expected_messages
    })
    .await;
    let outcome = match preparation {
        Err(_) => Err("favorites fixture did not reach its coordinated observation point"),
        Ok(expected_messages) => {
            release_favorite.send(()).unwrap();
            let progress = async {
                if case.fails_history() {
                    let failed_at = history_failure.await.expect("third history must fail");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    assert_eq!(
                        history_requests.load(Ordering::SeqCst),
                        3,
                        "favorites demand must not immediately repeat failed history"
                    );
                    // Ordinary demand cannot convert an unchanged failed page
                    // into immediate work. Periodic repair remains disabled.
                    for _ in 0..5 {
                        receiver.account_sync_notify.notify_one();
                        tokio::time::sleep(Duration::from_millis(40)).await;
                    }
                    assert_eq!(
                        history_requests.load(Ordering::SeqCst),
                        3,
                        "failed history must not self-retry or bypass backoff on notifications"
                    );
                    loop {
                        if receiver
                            .account_history(&receiver.account_id(), 100)
                            .unwrap()
                            .len()
                            == expected_messages
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    assert!(
                        failed_at.elapsed() >= Duration::from_millis(4900),
                        "recovery must retain the failure deadline"
                    );
                } else if case == HistoryAfterFavorites::Idle {
                    loop {
                        if receiver.device_sync_status().iter().any(|status| {
                            status.device_id == source.user_id() && status.phase == SyncPhase::Error
                        }) {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    assert_eq!(
                        history_requests.load(Ordering::SeqCst),
                        2,
                        "a favorite failure with no pending history must not create a hot retry loop"
                    );
                } else {
                    loop {
                        if receiver
                            .account_history(&receiver.account_id(), 100)
                            .unwrap()
                            .len()
                            == expected_messages
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    assert!(history_requests.load(Ordering::SeqCst) >= 3);
                }
            };
            let progress_bound = if case.fails_history() {
                RETRY_INTERVAL + Duration::from_secs(5)
            } else {
                RETRY_INTERVAL / 2
            };
            tokio::time::timeout(progress_bound, progress)
                .await
                .map_err(|_| "retained history work did not resume after favorites without periodic repair")
        }
    };
    *receiver.account_client_test_hook.lock().unwrap() = None;
    worker.abort();
    source_server.abort();
    wake_server.abort();
    let _ = worker.await;
    let _ = source_server.await;
    let _ = wake_server.await;
    outcome.expect("history/favorites progress contract");
}

#[tokio::test]
async fn account_history_failure_after_favorites_failure_retains_backoff() {
    history_progress_after_held_favorites(HistoryAfterFavorites::FailedHistory, true).await;
}

#[tokio::test]
async fn account_history_negotiation_timeout_after_favorites_failure_retains_backoff() {
    history_progress_after_held_favorites(HistoryAfterFavorites::TimedOutHistory, true).await;
}

#[tokio::test]
async fn account_history_after_favorites_success_retains_wake() {
    history_progress_after_held_favorites(HistoryAfterFavorites::Wake, false).await;
}

#[tokio::test]
async fn account_history_after_favorites_failure_retains_wake() {
    history_progress_after_held_favorites(HistoryAfterFavorites::Wake, true).await;
}

#[tokio::test]
async fn account_history_after_favorites_failure_retains_continuation() {
    history_progress_after_held_favorites(HistoryAfterFavorites::Continuation, true).await;
}

#[tokio::test]
async fn account_history_after_favorites_failure_waits_without_history_work() {
    history_progress_after_held_favorites(HistoryAfterFavorites::Idle, true).await;
}

#[tokio::test]
async fn manifest_only_sibling_reports_waiting_for_files_without_transport_error() {
    use tokio::net::TcpListener;
    let (dir, original, source) = sibling_nodes();
    for node in [&original, &source] {
        node.set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
    }
    let path = dir.path().join("unavailable.txt");
    std::fs::write(&path, b"bytes remain only on the offline original").unwrap();
    let (_, file) = original
        .enqueue_file_to_account(&original.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let (cards, _, _) = original.export_sync_records(
        &source.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    );
    source
        .apply_account_history_page(&cards, AccountSyncVersion::V2)
        .unwrap();
    assert!(!source.file_ready_to_save(file).unwrap());
    let receiver = open_sibling(&dir.path().join("third"), &source.account);
    for (owner, other) in [(&source, &receiver), (&receiver, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(super::super::account_devices::AccountDevice {
                public: other.identity.public(),
                certificate: source.account.certify(&other.identity.public().ed25519_pub),
            })
            .unwrap();
        owner
            .set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let worker = tokio::spawn(receiver.clone().run_account_history_loop());
    let status = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            if let Some(status) = receiver
                .device_sync_status()
                .into_iter()
                .find(|s| s.device_id == source.user_id())
                && (status.error.is_some()
                    || serde_json::to_value(status.phase).unwrap() == "waiting_for_files")
            {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    let status = status.expect("a bounded exchange reports attachment availability");
    assert_eq!(status.pending_attachments, 1);
    assert_eq!(
        status.error, None,
        "a certified source without cached bytes is not a failed transport"
    );
    assert_eq!(
        serde_json::to_value(status.phase).unwrap(),
        "waiting_for_files"
    );
    assert!(!receiver.media.contains(file));
}

async fn manifest_only_attachment_fixture(
    count: usize,
) -> (
    tempfile::TempDir,
    Arc<Node>,
    Arc<Node>,
    Vec<(ConversationId, std::path::PathBuf)>,
) {
    let (dir, original, source) = sibling_nodes();
    for node in [&original, &source] {
        node.set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
    }
    let mut files = Vec::new();
    for index in 0..count {
        let path = dir.path().join(format!("missing-{index}.bin"));
        std::fs::write(&path, format!("original retained bytes {index}")).unwrap();
        let (_, file) = original
            .enqueue_file_to_account(&original.account_id(), &path, crate::file::FileKind::File)
            .await
            .unwrap();
        files.push((file, path));
    }
    let mut after = None;
    loop {
        let (cards, next, _) = original.export_sync_records(
            &source.identity.public(),
            after,
            true,
            true,
            AccountSyncVersion::V2,
        );
        source
            .apply_account_history_page(&cards, AccountSyncVersion::V2)
            .unwrap();
        if next.is_none() {
            break;
        }
        after = next;
    }
    let receiver = open_sibling(&dir.path().join("third"), &source.account);
    for (owner, other) in [(&source, &receiver), (&receiver, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(super::super::account_devices::AccountDevice {
                public: other.identity.public(),
                certificate: source.account.certify(&other.identity.public().ed25519_pub),
            })
            .unwrap();
        owner
            .set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
    }
    files.sort_by_key(|(file, _)| *file.as_bytes());
    (dir, source, receiver, files)
}

fn restore_attachment_bytes(source: &Node, file: ConversationId, path: &std::path::Path) {
    let name = source
        .files
        .lock()
        .unwrap()
        .manifest(file)
        .unwrap()
        .unwrap()
        .name()
        .to_string();
    source.media.store_from_path(file, &name, path).unwrap();
}

#[tokio::test]
async fn checked_attachment_nine_unavailable_files_do_not_starve_available_bytes() {
    let (_dir, source, receiver, files) = manifest_only_attachment_fixture(10).await;
    let (available, path) = files.last().unwrap();
    restore_attachment_bytes(&source, *available, path);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let worker = tokio::spawn(receiver.clone().run_account_history_loop());
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if receiver.media.contains(*available)
                && receiver.device_sync_status().iter().any(|status| {
                    status.device_id == source.user_id()
                        && status.pending_attachments == 9
                        && status.phase == SyncPhase::WaitingForFiles
                        && status.error.is_none()
                })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    result.expect("nine authenticated unavailable terminals cannot block a later available file");
}

#[tokio::test]
async fn checked_attachment_late_source_bytes_retry_after_bounded_cooldown() {
    let (_dir, source, receiver, files) = manifest_only_attachment_fixture(1).await;
    let (file, path) = &files[0];
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let worker = tokio::spawn(receiver.clone().run_account_history_loop());
    tokio::time::timeout(Duration::from_secs(4), async {
        while !receiver.device_sync_status().iter().any(|status| {
            status.device_id == source.user_id() && status.phase == SyncPhase::WaitingForFiles
        }) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    restore_attachment_bytes(&source, *file, path);
    // Ordinary wake/heartbeat does not discard the per-file negative cache.
    receiver.account_sync_notify.notify_one();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!receiver.media.contains(*file));
    tokio::time::pause();
    tokio::time::advance(ATTACHMENT_AVAILABILITY_TTL + RETRY_INTERVAL).await;
    tokio::time::resume();
    receiver.request_sibling_pull(&source.identity.public());
    let result = tokio::time::timeout(Duration::from_secs(4), async {
        while !receiver.media.contains(*file) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    result.expect("periodic retry obtains newly available bytes without original-device approval");
}

#[tokio::test]
async fn checked_attachment_source_off_is_typed_but_wrong_root_discloses_nothing() {
    let (_dir, source, receiver, files) = manifest_only_attachment_fixture(1).await;
    let file = files[0].0;
    let (cards, _, _) = source.export_sync_records(
        &receiver.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    );
    for device in source.linked_devices() {
        receiver
            .account_devices
            .lock()
            .unwrap()
            .insert(device)
            .unwrap();
    }
    receiver
        .apply_account_history_page(&cards, AccountSyncVersion::V2)
        .unwrap();
    source
        .set_device_sync_category(SyncCategory::Attachments, false)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let mut unsupported = false;
    assert_eq!(
        receiver
            .pull_account_attachment_optional(
                &peer,
                file,
                AccountSyncVersion::V2,
                true,
                &mut unsupported
            )
            .await
            .unwrap(),
        AttachmentOutcome::SourceDisabled
    );
    assert!(!unsupported);
    let mut io = receiver
        .privacy_dial(peer.addr, &peer.public)
        .await
        .unwrap();
    send_frame(
        &mut io,
        AccountSyncVersion::V2,
        &AccountHistoryFrame::AttachmentRequestChecked {
            account_id: Account::generate().account_id(),
            file_conv: *file.as_bytes(),
        },
    )
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), io.recv())
            .await
            .unwrap()
            .is_err()
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn checked_attachment_legacy_fallback_preserves_reusable_history_session() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (dir, source, receiver) = sibling_nodes();
    for node in [&source, &receiver] {
        node.set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
    }
    let path = dir.path().join("legacy.bin");
    std::fs::write(&path, b"legacy retained bytes").unwrap();
    let (_, file) = source
        .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let (cards, _, _) = source.export_sync_records(
        &receiver.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    );
    receiver
        .apply_account_history_page(&cards, AccountSyncVersion::V2)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = reusable_sibling_peer(
        dir.path(),
        &receiver,
        &source,
        listener.local_addr().unwrap(),
    );
    let rejected = Arc::new(AtomicUsize::new(0));
    let count = rejected.clone();
    let node = source.clone();
    let server = tokio::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                incoming=listener.accept()=>{
                    let (stream,_)=incoming.unwrap();let node=node.clone();let count=count.clone();
                    tasks.spawn(async move {
                        let mut io=node.privacy_accept(stream).await.unwrap();
                        while let Ok(bytes)=io.recv().await {
                            let (version,frame)=AccountHistoryFrame::decode_versioned(&bytes).unwrap();
                            let request=match frame {
                                AccountHistoryFrame::SessionRequest {request_id,request}=>{
                                    if matches!(request,super::super::account_sync_wire::AccountSessionRequest::AttachmentChecked {..}) {count.fetch_add(1,Ordering::SeqCst);break;}
                                    send_frame(&mut io,version,&AccountHistoryFrame::SessionReady {request_id}).await.unwrap();request.into_frame()
                                },frame=>frame,
                            };
                            match request {
                                AccountHistoryFrame::AttachmentRequest {account_id,file_conv,..}=>{if !node.serve_account_attachment(&mut io,version,&account_id,ConversationId::new(file_conv)).await {break;}},
                                AccountHistoryFrame::Request {account_id,cursor,known_digest,wanted,..}=>{if !node.serve_account_history(&mut io,version,&account_id,cursor,known_digest,wanted).await {break;}},
                                _=>panic!("unexpected legacy request"),
                            }
                        }
                    });
                },_=tasks.join_next(),if !tasks.is_empty()=>{}
            }
        }
    });
    let mut unsupported = false;
    assert_eq!(
        receiver
            .pull_account_attachment_optional(
                &peer,
                file,
                AccountSyncVersion::V2,
                true,
                &mut unsupported
            )
            .await
            .unwrap(),
        AttachmentOutcome::Complete
    );
    assert!(unsupported);
    assert_eq!(rejected.load(Ordering::SeqCst), 1);
    // A peer-wide negative capability decision suppresses later per-file probes.
    let mut ignored = false;
    receiver
        .pull_account_attachment_optional(
            &peer,
            file,
            AccountSyncVersion::V2,
            !unsupported,
            &mut ignored,
        )
        .await
        .unwrap();
    receiver
        .pull_account_history_page(&peer, None, [0; 32])
        .await
        .unwrap();
    assert_eq!(rejected.load(Ordering::SeqCst), 1);
    let key = receiver.peer_endpoint_key(peer.addr, &peer.public);
    assert!(
        receiver.sessions.account_capability_due(&key),
        "optional attachment close cannot disable common reusable history"
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn checked_attachment_corrupt_retained_bytes_remain_an_integrity_failure() {
    let (_dir, source, receiver, files) = manifest_only_attachment_fixture(1).await;
    let (file, path) = &files[0];
    restore_attachment_bytes(&source, *file, path);
    for device in source.linked_devices() {
        receiver
            .account_devices
            .lock()
            .unwrap()
            .insert(device)
            .unwrap();
    }
    let (cards, _, _) = source.export_sync_records(
        &receiver.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    );
    receiver
        .apply_account_history_page(&cards, AccountSyncVersion::V2)
        .unwrap();
    let encrypted = source.media.path(*file).unwrap();
    std::fs::write(encrypted, b"corrupt test-owned encrypted media").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let mut unsupported = false;
    let result = receiver
        .pull_account_attachment_optional(
            &peer,
            *file,
            AccountSyncVersion::V2,
            true,
            &mut unsupported,
        )
        .await;
    assert!(
        result.is_err(),
        "decrypt/staging corruption must never be reported as unavailable"
    );
    assert!(!receiver.media.contains(*file));
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn checked_attachment_unknown_erased_and_unshared_ids_have_identical_negative_shape() {
    let (dir, source, receiver) = sibling_nodes();
    for node in [&source, &receiver] {
        node.set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
    }
    let path = dir.path().join("negative-shape.bin");
    std::fs::write(&path, b"retained but never disclosed to this request").unwrap();
    let (erased_event, erased) = source
        .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let own = account_conversation_id(&source.account_id(), &source.account_id());
    source
        .delivery
        .lock()
        .unwrap()
        .erase_file(own, erased_event)
        .unwrap();
    let channel = source
        .create_channel("private group", vec![])
        .await
        .unwrap();
    let (_, unshared) = source
        .enqueue_file_channel_progress_expiring_if(
            channel,
            &path,
            crate::file::FileKind::File,
            |_| {},
            None,
            |commit| commit(),
        )
        .await
        .unwrap();
    source
        .set_channel_replica_enabled(channel, false)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let mut lengths = Vec::new();
    for file in [ConversationId::new([208; 32]), erased, unshared] {
        let request = AccountHistoryFrame::AttachmentRequestChecked {
            account_id: receiver.account_id(),
            file_conv: *file.as_bytes(),
        };
        let mut io = receiver
            .begin_account_exchange(&peer, AccountSyncVersion::V2, request)
            .await
            .unwrap();
        let bytes = tokio::time::timeout(Duration::from_secs(2), io.recv())
            .await
            .unwrap()
            .expect("authorized negative response carries no existence distinction");
        assert_eq!(
            AccountHistoryFrame::decode_versioned(&bytes),
            Some((
                AccountSyncVersion::V2,
                AccountHistoryFrame::AttachmentUnavailable {
                    file_conv: *file.as_bytes(),
                    source_disabled: false
                }
            ))
        );
        lengths.push(bytes.len());
        io.recycle(&receiver);
    }
    assert!(lengths.windows(2).all(|pair| pair[0] == pair[1]));
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn recalled_direct_plaintext_is_not_exported_from_cached_archive_to_new_sibling() {
    let (dir, source, first) = sibling_nodes();
    let target = source
        .enqueue_to_account(
            &source.account_id(),
            b"recalled private body must not leave source",
            None,
        )
        .await
        .unwrap();
    let (before, _, _) = source.export_sync_records(
        &first.identity.public(),
        None,
        true,
        false,
        AccountSyncVersion::V2,
    );
    assert!(before.iter().any(|record|matches!(record,HistoryRecord::Direct(record) if record.event_id==*target.as_bytes())));
    source
        .recall_account(&source.account_id(), target)
        .await
        .unwrap();
    let (after, _, _) = source.export_sync_records(
        &first.identity.public(),
        None,
        true,
        false,
        AccountSyncVersion::V2,
    );
    assert!(!after.iter().any(|record|matches!(record,HistoryRecord::Direct(record) if record.event_id==*target.as_bytes())),"a known recall invalidates an already built archive selector before any plaintext export");
    let third = open_sibling(&dir.path().join("newly-linked-third"), &source.account);
    for (owner, other) in [(&source, &third), (&third, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(super::super::account_devices::AccountDevice {
                public: other.identity.public(),
                certificate: source.account.certify(&other.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&third, &source, listener.local_addr().unwrap());
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    third
        .pull_account_history_page(&peer, None, [0; 32])
        .await
        .unwrap();
    assert!(
        !third
            .account_history(&third.account_id(), 10)
            .unwrap()
            .iter()
            .any(|row| row.id == target)
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn recalled_history_snapshot_never_emits_a_later_plaintext_frame() {
    let (_dir, source, receiver) = sibling_nodes();
    let target = source
        .enqueue_to_account(&source.account_id(), b"cancel this prepared page", None)
        .await
        .unwrap();
    let controls = source.private_dm_control_revision();
    source
        .recall_account(&source.account_id(), target)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut io = source.privacy_accept(stream).await.unwrap();
        source
            .send_account_history_frame(
                &mut io,
                AccountSyncVersion::V2,
                source.device_sync_policy_snapshot().1,
                controls,
                &AccountHistoryFrame::RecordChunk {
                    bytes: b"prepared recalled plaintext".to_vec(),
                },
            )
            .await
    });
    let mut io = receiver
        .privacy_dial(peer.addr, &peer.public)
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), io.recv())
            .await
            .unwrap()
            .is_err()
    );
    assert!(server.await.unwrap().is_err());
}

#[tokio::test]
async fn account_sync_sibling_recalls_imported_saved_text() {
    sibling_recalls_saved_item(false).await;
}

#[tokio::test]
async fn account_sync_sibling_recalls_imported_protected_saved_card() {
    sibling_recalls_saved_item(true).await;
}

async fn sibling_recalls_saved_item(protected_file: bool) {
    let (dir, source, sibling) = sibling_nodes();
    for node in [&source, &sibling] {
        node.set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
    }
    let account = source.account_id();
    let target = if protected_file {
        let path = dir.path().join("protected-saved.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nprivate saved item").unwrap();
        source
            .enqueue_protected_file_to_account_progress_expiring_if(
                &account,
                &path,
                crate::file::FileKind::Media,
                |_| {},
                None,
                crate::protection::MessageProtection::Click,
                |commit| commit(),
            )
            .await
            .unwrap()
            .0
    } else {
        source
            .enqueue_to_account(&account, b"saved on the original device", None)
            .await
            .unwrap()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&sibling, &source, listener.local_addr().unwrap());
    let source_proof = source.signed_announce("source", listener.local_addr().unwrap().port());
    let sibling_proof = sibling.signed_announce("sibling", 9);
    for (node, directory, proof) in [
        (&source, dir.path().join("source"), &source_proof),
        (&sibling, dir.path().join("receiver"), &sibling_proof),
    ] {
        node.configure_privacy(
            &directory,
            "pw",
            proof,
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
    }
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(source.clone().run_accept_loop(listener));
    sibling
        .pull_account_history_page(&peer, None, [0; 32])
        .await
        .unwrap();
    let conversation = super::super::conversation::account_conversation_id(&account, &account);
    assert!(
        sibling
            .sentlog
            .lock()
            .unwrap()
            .entries(&conversation)
            .is_empty()
    );
    let imported = sibling.account_history(&account, 10).unwrap();
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].id, target);
    assert!(imported[0].from_me);
    assert_eq!(imported[0].file.is_some(), protected_file);
    if protected_file {
        let protected = sibling
            .received_files
            .lock()
            .unwrap()
            .entries(&conversation)
            .into_iter()
            .find(|row| row.event_id == target)
            .unwrap();
        let ordinary = crate::file::FileManifest {
            name: "ordinary.png".into(),
            size: 0,
            mime: "image/png".into(),
            checksum: crate::file::file_checksum(&[]),
            file_key: [0; 32],
            file_conv: ConversationId::new([41; 32]),
            chunk_count: 1,
        }
        .encode();
        let now = super::super::node::now_millis();
        let expired = now - super::super::recall::RECALL_WINDOW_MS - 1;
        for (index, author, payload, wall_clock) in [
            (41, "ff".repeat(16), protected.plaintext, now),
            (42, sibling.user_id(), ordinary, expired),
            (43, sibling.user_id(), b"malformed manifest".to_vec(), now),
        ] {
            let invalid = EventId::new([index; 32]);
            sibling
                .received_files
                .lock()
                .unwrap()
                .record(conversation, author, wall_clock, &payload, invalid)
                .unwrap();
            assert!(sibling.recall_account(&account, invalid).await.is_err());
            assert!(
                !sibling
                    .recalls
                    .lock()
                    .unwrap()
                    .targets(&conversation)
                    .contains(&invalid)
            );
        }
        assert!(
            sibling
                .account_documents(super::super::AccountDocumentDomain::DmRecall, None, 64,)
                .unwrap()
                .items
                .is_empty(),
            "invalid cached cards cannot mint account recall controls"
        );
    }
    sibling.recall_account(&account, target).await.unwrap();
    assert!(
        sibling
            .account_history(&account, 10)
            .unwrap()
            .iter()
            .find(|row| row.id == target)
            .unwrap()
            .recalled
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if source.account_history(&account, 10).unwrap()[0].recalled {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the original device accepts a sibling's Saved Messages recall");
    tasks.shutdown().await;
}

#[tokio::test]
async fn recalled_private_file_blocks_late_cards_and_stale_sibling_byte_release() {
    let (dir, original, stale) = sibling_nodes();
    let receiver = open_sibling(&dir.path().join("file-receiver"), &original.account);
    let late = open_sibling(&dir.path().join("late-file-receiver"), &original.account);
    for owner in [&original, &stale, &receiver, &late] {
        owner
            .set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
        for other in [&original, &stale, &receiver, &late] {
            if owner.user_id() != other.user_id() {
                owner
                    .account_devices
                    .lock()
                    .unwrap()
                    .insert(super::super::account_devices::AccountDevice {
                        public: other.identity.public(),
                        certificate: original
                            .account
                            .certify(&other.identity.public().ed25519_pub),
                    })
                    .unwrap();
            }
        }
    }
    let path = dir.path().join("protected.png");
    std::fs::write(&path, b"\x89PNG\r\n\x1a\nprivate recalled image").unwrap();
    let (target, file) = original
        .enqueue_protected_file_to_account_progress_expiring_if(
            &original.account_id(),
            &path,
            crate::file::FileKind::Media,
            |_| {},
            None,
            crate::protection::MessageProtection::Click,
            |commit| commit(),
        )
        .await
        .unwrap();
    let (cards, _, _) = original.export_sync_records(
        &stale.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    );
    stale
        .apply_account_history_page(&cards, AccountSyncVersion::V2)
        .unwrap();
    receiver
        .apply_account_history_page(&cards, AccountSyncVersion::V2)
        .unwrap();
    let selected = receiver
        .received_files
        .lock()
        .unwrap()
        .entry(target)
        .unwrap()
        .unwrap();
    let original_proof = receiver
        .account_file_proofs
        .lock()
        .unwrap()
        .get(&target)
        .unwrap()
        .unwrap();
    assert!(
        receiver
            .file_message_identities
            .lock()
            .unwrap()
            .row_author_account(&selected)
            .unwrap()
            .is_none(),
        "personal saved-file recall must not depend on an optional identity bundle"
    );
    assert_eq!(
        receiver
            .file_message_row_author_account(&selected, Some(&original_proof))
            .unwrap(),
        Some(original.account_id())
    );
    let mut forged = original_proof.clone();
    forged.wall_clock = forged.wall_clock.wrapping_add(1);
    assert!(
        receiver
            .file_message_row_author_account(&selected, Some(&forged))
            .unwrap()
            .is_none(),
        "a matching claimed author cannot replace a valid original signature"
    );
    let mut misbound = selected.clone();
    misbound.from = crate::identity::device::DeviceIdentity::generate().user_id();
    assert!(
        receiver
            .file_message_row_author_account(&misbound, Some(&original_proof))
            .unwrap()
            .is_none(),
        "the signed original must bind the selected row, not just a supplied sender string"
    );
    restore_attachment_bytes(&stale, file, &path);
    original
        .recall_account(&original.account_id(), target)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let original_server = tokio::spawn(original.clone().run_accept_loop(listener));
    for node in [&receiver, &late] {
        let peer = sibling_peer(node, &original, address);
        let mut cursor = super::super::account_documents::sync::DocumentSyncCursor::default();
        for _ in 0..12 {
            node.pull_account_documents_page(&peer, &mut cursor)
                .await
                .unwrap();
        }
        assert!(
            node.private_dm_message_recalled(&node.account_id(), target, &node.account_id())
                .unwrap()
        );
    }
    late.apply_account_history_page(&cards, AccountSyncVersion::V2)
        .unwrap();
    assert!(
        late.file_progress(file).unwrap().is_none(),
        "a canonical recall arriving first prevents a late signed card from installing its content key"
    );
    original_server.abort();
    let _ = original_server.await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &stale, listener.local_addr().unwrap());
    let stale_server = tokio::spawn(stale.clone().run_accept_loop(listener));
    let mut unsupported = false;
    let result = receiver
        .pull_account_attachment_optional(
            &peer,
            file,
            AccountSyncVersion::V2,
            true,
            &mut unsupported,
        )
        .await;
    assert!(
        result.is_err(),
        "known recall denies verified bytes from an offline stale sibling at final commit"
    );
    assert!(!receiver.media.contains(file));
    let (after, _, _) = original.export_sync_records(
        &late.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    );
    assert!(!after.iter().any(
        |row| matches!(row,HistoryRecord::FileCard(record) if record.event_id==*target.as_bytes())
    ));
    stale_server.abort();
    let _ = stale_server.await;
}

#[tokio::test]
async fn owned_read_failure_aborts_archive_and_valid_file_proof_fallback() {
    let (dir, source, receiver) = sibling_nodes();
    let path = dir.path().join("proof.bin");
    std::fs::write(&path, b"independent valid proof").unwrap();
    let (_, file) = source
        .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let (records, _, _) = source.export_sync_records(
        &receiver.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    );
    let card = records
        .into_iter()
        .find_map(|record| match record {
            HistoryRecord::FileCard(card) => Some(card),
            _ => None,
        })
        .unwrap();
    receiver
        .import_account_file_card(&card, AccountSyncVersion::V2)
        .unwrap();
    assert!(
        receiver
            .attachment_for_sibling(file, &source.identity.public())
            .unwrap()
            .is_some(),
        "absent event may use the valid independent proof"
    );
    receiver.log.lock().unwrap().fail_reads(true);
    assert!(matches!(
        receiver.attachment_for_sibling(file, &source.identity.public()),
        Err(NodeError::Log(crate::eventlog::LogError::Io(_)))
    ));
    let Err(error) = receiver.prepare_account_export(
        &source.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    ) else {
        panic!("read failure must abort archive selection");
    };
    assert!(matches!(
        error,
        NodeError::Log(crate::eventlog::LogError::Io(_))
    ));
    assert!(
        std::error::Error::source(&error)
            .unwrap()
            .downcast_ref::<crate::eventlog::LogError>()
            .is_some()
    );
    receiver.log.lock().unwrap().fail_reads(false);
    assert!(
        !receiver
            .prepare_account_export(
                &source.identity.public(),
                None,
                true,
                true,
                AccountSyncVersion::V2
            )
            .unwrap()
            .0
            .is_empty()
    );
    receiver.log.lock().unwrap().fail_reads(true);
    assert!(
        matches!(
            receiver.prepare_account_export(
                &source.identity.public(),
                None,
                true,
                true,
                AccountSyncVersion::V2
            ),
            Err(NodeError::Log(crate::eventlog::LogError::Io(_)))
        ),
        "a cached archive index must not hide materialization read failure"
    );
}

#[tokio::test]
async fn foreign_public_profile_documents_cross_certified_loopback_with_profile_consent() {
    use super::super::account_documents::{AccountDocumentDomain, sync::DocumentSyncCursor};
    let (_dir, source, receiver) = sibling_nodes();
    for node in [&source, &receiver] {
        for category in [
            SyncCategory::History,
            SyncCategory::Appearance,
            SyncCategory::Contacts,
        ] {
            node.set_device_sync_category(category, false).unwrap();
        }
    }
    let foreign = Account::generate();
    let profile = super::super::AccountProfile::new(
        &foreign,
        10,
        "Offline group owner".into(),
        "Original signed biography".into(),
        Some(b"offline owner photo".to_vec()),
    );
    source.receive_account_profile(&profile).unwrap();
    source
        .publish_public_profile_document(&foreign.account_id())
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    sibling_peer(&source, &receiver, "127.0.0.1:9".parse().unwrap());
    let server = tokio::spawn(source.clone().run_accept_loop(listener));

    source
        .set_device_sync_category(SyncCategory::Profile, false)
        .unwrap();
    let mut cursor = DocumentSyncCursor::default();
    for _ in 0..16 {
        receiver
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .unwrap();
    }
    assert!(
        receiver
            .account_profile(&foreign.account_id())
            .unwrap()
            .is_none()
    );
    assert!(
        receiver
            .account_documents(AccountDocumentDomain::PublicProfile, None, 64)
            .unwrap()
            .items
            .is_empty()
    );

    source
        .set_device_sync_category(SyncCategory::Profile, true)
        .unwrap();
    receiver
        .set_device_sync_category(SyncCategory::Profile, false)
        .unwrap();
    let mut cursor = DocumentSyncCursor::default();
    for _ in 0..16 {
        receiver
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .unwrap();
    }
    assert!(
        receiver
            .account_profile(&foreign.account_id())
            .unwrap()
            .is_none()
    );
    assert!(
        receiver
            .account_documents(AccountDocumentDomain::PublicProfile, None, 64)
            .unwrap()
            .items
            .is_empty()
    );

    receiver
        .set_device_sync_category(SyncCategory::Profile, true)
        .unwrap();
    let mut cursor = DocumentSyncCursor::default();
    tokio::time::timeout(Duration::from_secs(5), async {
        while receiver
            .account_profile(&foreign.account_id())
            .unwrap()
            .as_ref()
            != Some(&profile)
        {
            receiver
                .pull_account_documents_page(&peer, &mut cursor)
                .await
                .unwrap();
        }
    })
    .await
    .expect("certified sibling imports the offline account's original signed profile");
    assert_eq!(
        receiver.peer_avatar(&foreign.account_id()).unwrap(),
        profile.avatar
    );
    assert!(
        receiver
            .account_documents(AccountDocumentDomain::AvatarOverride, None, 64)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        receiver.list_channels().unwrap().is_empty(),
        "presentation replication grants no physical membership"
    );
    assert!(!receiver.device_sync_policy().history);
    assert!(!receiver.device_sync_policy().appearance);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn account_file_history_deduplicates_recipient_device_manifest_copies() {
    let (dir, source, receiver) = sibling_nodes();
    let sender = open_sibling(&dir.path().join("sender"), &Account::generate());
    let address = "127.0.0.1:9".parse().unwrap();
    for recipient in [&source, &receiver] {
        sibling_peer(&sender, recipient, address);
        sibling_peer(recipient, &sender, address);
    }
    let path = dir.path().join("wave.bin");
    std::fs::write(&path, b"one logical attachment").unwrap();
    let (id, file) = sender
        .enqueue_file_to_account(&receiver.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let destinations = sender
        .delivery
        .lock()
        .unwrap()
        .message(id)
        .unwrap()
        .destinations
        .clone();
    assert_eq!(destinations.len(), 2);
    assert_ne!(destinations[0].event.id, destinations[1].event.id);
    for recipient in [&source, &receiver] {
        let event = destinations
            .iter()
            .find(|destination| destination.device == recipient.identity.public())
            .unwrap()
            .event
            .clone();
        recipient
            .log
            .lock()
            .unwrap()
            .append_durable(event.clone())
            .unwrap();
        recipient.process_file_events(event.conversation_id);
        assert_eq!(
            recipient
                .account_history(&sender.account_id(), 10)
                .unwrap()
                .len(),
            1
        );
    }
    let (records, _, _) = source.export_sync_records(
        &receiver.identity.public(),
        None,
        true,
        true,
        AccountSyncVersion::V2,
    );
    let mut imported = 0;
    for record in records {
        if let HistoryRecord::FileCard(record) = record {
            receiver
                .import_account_file_card(&record, AccountSyncVersion::V2)
                .unwrap();
            imported += 1;
        }
    }
    assert_eq!(imported, 1);
    assert_eq!(
        receiver
            .account_history(&sender.account_id(), 10)
            .unwrap()
            .len(),
        2,
        "physical copies remain distinct before authenticated identity metadata arrives"
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &sender, listener.local_addr().unwrap());
    let server = tokio::spawn(sender.clone().run_accept_loop(listener));
    let stranger = open_sibling(&dir.path().join("stranger"), &Account::generate());
    let stranger_peer = sibling_peer(&stranger, &sender, peer.addr);
    let mut unrelated = stranger
        .privacy_dial(stranger_peer.addr, &stranger_peer.public)
        .await
        .unwrap();
    let unrelated_manifest = destinations
        .iter()
        .find(|destination| destination.device == receiver.identity.public())
        .unwrap()
        .event
        .id;
    assert!(
        super::super::session::request_file_message_identities(
            &mut unrelated,
            vec![(file, unrelated_manifest)],
            vec![]
        )
        .await
        .unwrap()
        .is_empty(),
        "an authenticated unrelated account cannot fetch a private attachment identity bundle"
    );
    drop(unrelated);
    let manifest = destinations
        .iter()
        .find(|destination| destination.device == receiver.identity.public())
        .unwrap()
        .event
        .id;
    let mut channel = receiver
        .privacy_sync_dial(peer.addr, &peer.public)
        .await
        .unwrap();
    receiver
        .exchange_file_message_identities(&mut channel, vec![(file, manifest)], vec![])
        .await
        .unwrap();
    drop(channel);
    server.abort();
    let _ = server.await;
    let history = receiver.account_history(&sender.account_id(), 10).unwrap();
    assert_eq!(
        history.len(),
        1,
        "one send to two devices is one logical file card"
    );
    assert_eq!(history[0].file.as_ref().unwrap().file_conv, file);
    // An unchanged V2 page still repairs metadata-only siblings, without blobs.
    for node in [&source, &receiver] {
        node.set_device_sync_category(SyncCategory::History, true)
            .unwrap();
        node.set_device_sync_category(SyncCategory::Attachments, false)
            .unwrap();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&source, &receiver, listener.local_addr().unwrap());
    let (_, _, digest) = receiver.export_sync_records(
        &source.identity.public(),
        None,
        true,
        false,
        AccountSyncVersion::V2,
    );
    let server = tokio::spawn(receiver.clone().run_accept_loop(listener));
    source
        .pull_account_history_page(&peer, None, digest)
        .await
        .unwrap();
    let source_manifest = destinations
        .iter()
        .find(|destination| destination.device == source.identity.public())
        .unwrap()
        .event
        .id;
    let host = account_conversation_id(&source.account_id(), &sender.account_id());
    assert!(
        source
            .has_file_message_identity(host, source_manifest)
            .unwrap()
    );
    assert!(
        !source.has_media(file),
        "identity reconciliation does not fetch image or attachment bytes"
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn file_identity_repair_bounds_each_history_scan_and_advances_past_legacy_rows() {
    let (dir, _source, receiver) = sibling_nodes();
    let sender = open_sibling(&dir.path().join("identity-source"), &Account::generate());
    let address = "127.0.0.1:9".parse().unwrap();
    sibling_peer(&sender, &receiver, address);
    sibling_peer(&receiver, &sender, address);
    let path = dir.path().join("bounded.bin");
    std::fs::write(&path, b"metadata source").unwrap();
    let (id, file) = sender
        .enqueue_file_to_account(&receiver.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let row = sender
        .received_files
        .lock()
        .unwrap()
        .entry(id)
        .unwrap()
        .unwrap()
        .clone();
    {
        let mut rows = receiver.received_files.lock().unwrap();
        for index in 0u32..256 {
            let mut legacy = row.clone();
            let mut event = [101; 32];
            event[..4].copy_from_slice(&index.to_be_bytes());
            legacy.event_id = EventId::new(event);
            legacy.plaintext = b"unreadable legacy card".to_vec();
            rows.record_file_alias_durable(&legacy).unwrap();
        }
        let mut unrelated = row.clone();
        unrelated.conversation = ConversationId::new([73; 32]);
        unrelated.event_id = EventId::new([74; 32]);
        rows.record_file_alias_durable(&unrelated).unwrap();
    }
    sender
        .file_message_identity_bundle(id)
        .unwrap()
        .expect("retained file identity");
    assert!(
        sender
            .has_file_message_identity(row.conversation, id)
            .unwrap()
    );
    let known_reads = sender.received_files.lock().unwrap().body_reads();
    assert!(
        sender
            .pending_file_message_identities(&receiver.identity.public())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        sender.received_files.lock().unwrap().body_reads(),
        known_reads,
        "an indexed identity needs no archive body to establish that it is known"
    );
    for _ in 0..17 {
        let before = receiver.received_files.lock().unwrap().body_reads();
        assert!(
            receiver
                .pending_file_message_identities(&sender.identity.public())
                .unwrap()
                .is_empty(),
            "each pass examines at most16 legacy rows before retaining its cursor"
        );
        let after = receiver.received_files.lock().unwrap().body_reads();
        assert_eq!(
            after, before,
            "non-manifest archive rows need no body reads"
        );
    }
    let header_reads = super::super::transcript_repository::take_header_reads_for_test;
    header_reads();
    assert!(
        receiver
            .pending_file_message_identities(&sender.identity.public())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        header_reads(),
        0,
        "a completed unchanged scan should not reopen archive headers"
    );
    receiver
        .received_files
        .lock()
        .unwrap()
        .record_file_alias_durable(&row)
        .unwrap();
    for _ in 0..16 {
        assert!(
            receiver
                .pending_file_message_identities(&sender.identity.public())
                .unwrap()
                .is_empty()
        );
    }
    let missing_reads = receiver.received_files.lock().unwrap().body_reads();
    assert_eq!(
        receiver
            .pending_file_message_identities(&sender.identity.public())
            .unwrap(),
        vec![(file, id)],
        "the next bounded pass reaches later metadata instead of restarting at old rows"
    );
    assert_eq!(
        receiver.received_files.lock().unwrap().body_reads() - missing_reads,
        1,
        "only the missing identity in this peer's conversation needs its manifest"
    );
}

#[tokio::test]
async fn optional_identity_request_rejection_preserves_reusable_account_capability() {
    use super::super::account_sync_wire::AccountSessionRequest;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    let (dir, source, receiver) = sibling_nodes();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = reusable_sibling_peer(
        dir.path(),
        &receiver,
        &source,
        listener.local_addr().unwrap(),
    );
    let accepted = Arc::new(AtomicUsize::new(0));
    let server_count = accepted.clone();
    let server = tokio::spawn(async move {
        let mut sessions = tokio::task::JoinSet::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            server_count.fetch_add(1, Ordering::SeqCst);
            let source = source.clone();
            sessions.spawn(async move {
                let mut channel = source.privacy_accept(stream).await.unwrap();
                while let Ok(bytes) = channel.recv().await {
                    let Some((
                        AccountSyncVersion::V2,
                        AccountHistoryFrame::SessionRequest {
                            request_id,
                            request,
                        },
                    )) = AccountHistoryFrame::decode_versioned(&bytes)
                    else {
                        return;
                    };
                    // Emulate a deployed reusable sibling that predates just the
                    // appended identity request, rather than all account sessions.
                    let AccountSessionRequest::History {
                        account_id,
                        cursor,
                        known_digest,
                        wanted,
                        ..
                    } = request
                    else {
                        return;
                    };
                    send_frame(
                        &mut channel,
                        AccountSyncVersion::V2,
                        &AccountHistoryFrame::SessionReady { request_id },
                    )
                    .await
                    .unwrap();
                    if !source
                        .serve_account_history(
                            &mut channel,
                            AccountSyncVersion::V2,
                            &account_id,
                            cursor,
                            known_digest,
                            wanted,
                        )
                        .await
                    {
                        return;
                    }
                }
            });
        }
    });
    let mut rejected = false;
    receiver
        .pull_account_history_version(&peer, None, [0; 32], AccountSyncVersion::V2, &mut rejected)
        .await
        .unwrap();
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
    assert!(
        receiver
            .begin_account_exchange(
                &peer,
                AccountSyncVersion::V2,
                AccountHistoryFrame::FileMessageIdentitiesRequest {
                    account_id: receiver.account_id(),
                    requests: vec![([1; 32], [2; 32])],
                }
            )
            .await
            .is_err()
    );
    assert!(
        receiver
            .sessions
            .account_capability_due(&receiver.file_identity_endpoint_key(peer.addr, &peer.public)),
        "unknown identity metadata must not mark reusable account sessions unsupported"
    );
    for _ in 0..2 {
        receiver
            .pull_account_history_version(
                &peer,
                None,
                [0; 32],
                AccountSyncVersion::V2,
                &mut rejected,
            )
            .await
            .unwrap();
    }
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        3,
        "one fresh history connection after optional rejection must remain reusable"
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn private_control_noise_handshake_overtakes_queued_background_without_more_capacity() {
    use super::super::account_documents::sync::DocumentSyncCursor;
    use tokio::sync::oneshot;
    let (dir, source, receiver) = sibling_nodes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let peer = reusable_sibling_peer(dir.path(), &receiver, &source, address);
    let group = source
        .create_channel("Authentication priority", vec![])
        .await
        .unwrap();
    source.publish_account_group_access_for(group);
    let key = super::super::AccountDocumentKey::GroupControl {
        channel: hex::encode(group.as_bytes()),
        source_device: source.user_id(),
    };
    let expected = source.account_document_meta(&key).unwrap();
    let endpoint = receiver.peer_endpoint_key(address, &peer.public);
    let active = receiver
        .sessions
        .authentication_admission(endpoint.clone())
        .await
        .unwrap();
    let ordinary = receiver.sessions.authentication_admission(endpoint);
    tokio::pin!(ordinary);
    assert!(futures_util::poll!(&mut ordinary).is_pending());
    let (queued_tx, queued_rx) = oneshot::channel();
    let queued = Arc::new(std::sync::Mutex::new(Some(queued_tx)));
    let (noise_tx, noise_rx) = oneshot::channel();
    let noise = Arc::new(std::sync::Mutex::new(Some(noise_tx)));
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let public = peer.public.clone();
        move |observed, event| {
            if observed != public {
                return;
            }
            if event == "dial_authentication_admission_wait"
                && let Some(tx) = queued.lock().unwrap().take()
            {
                let _ = tx.send(());
            }
            if event == "dial_noise_begin"
                && let Some(tx) = noise.lock().unwrap().take()
            {
                let _ = tx.send(());
            }
        }
    }));
    let server = {
        let source = source.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let channel = source.privacy_accept(stream).await.unwrap();
            source.serve_connection(channel).await;
        })
    };
    let control = {
        let receiver = receiver.clone();
        tokio::spawn(async move {
            receiver
                .pull_account_documents_page(&peer, &mut DocumentSyncCursor::control())
                .await
        })
    };
    tokio::time::timeout(Duration::from_secs(8), queued_rx)
        .await
        .unwrap()
        .unwrap();
    drop(active);
    let (foreground_first, result) = tokio::time::timeout(Duration::from_secs(8), async {
        let foreground_first = tokio::select! {
            result = noise_rx => { result.unwrap(); true }
            guard = &mut ordinary => { drop(guard.unwrap()); false }
        };
        (foreground_first, control.await.unwrap())
    })
    .await
    .unwrap();
    let actual = receiver.account_document_meta(&key);
    // A successful Control Noise releases its gate; the older ordinary turn
    // must still be admitted afterward, without a new worker or TCP allowance.
    if foreground_first {
        drop(ordinary.await.unwrap());
    }
    *receiver.account_client_test_hook.lock().unwrap() = None;
    receiver.sessions.clear();
    source.runtime_work.close();
    receiver.runtime_work.close();
    server.abort();
    let _ = server.await;
    source.runtime_work.drain().await;
    receiver.runtime_work.drain().await;
    assert!(
        foreground_first,
        "queued ordinary work cannot take the Control Noise turn"
    );
    assert!(result.is_ok());
    assert_eq!(actual.as_ref(), Some(&expected));
}

#[tokio::test]
async fn indexed_file_eligibility_invalidates_history_and_archive_before_body_reads() {
    let (dir, source, receiver) = sibling_nodes();
    let own = source.account_id();
    let host = account_conversation_id(&own, &own);
    let path = dir.path().join("eligible.bin");
    std::fs::write(&path, b"validated eligibility").unwrap();
    source
        .enqueue_file_to_account(&own, &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let public = receiver.identity.public();
    let export = || {
        source
            .prepare_account_export(&public, None, false, true, AccountSyncVersion::V2)
            .unwrap()
    };
    assert_eq!(source.account_history(&own, 50).unwrap().len(), 1);
    assert_eq!(export().0.len(), 1);
    let header = source
        .received_files
        .lock()
        .unwrap()
        .header_scan_page(Some(&host), None, Default::default())
        .unwrap()
        .rows
        .remove(0);
    let entry = source
        .received_files
        .lock()
        .unwrap()
        .row_by_ordinal(header.ordinal)
        .unwrap()
        .unwrap();
    let proof = source
        .log
        .lock()
        .unwrap()
        .get(&entry.event_id)
        .unwrap()
        .or_else(|| {
            source
                .account_file_proofs
                .lock()
                .unwrap()
                .get(&entry.event_id)
                .unwrap()
        })
        .unwrap();
    let transcript_revision = source.received_files.lock().unwrap().revision();
    let before = source.received_files.lock().unwrap().body_reads();
    let book = source.files.lock().unwrap().clone();
    let revision = book.begin_reconcile().unwrap();
    book.stage_revoke(header.ordinal).unwrap();
    book.finish_reconcile(revision).unwrap();
    assert!(book.revision().unwrap() > revision);
    assert_eq!(
        source.received_files.lock().unwrap().revision(),
        transcript_revision
    );
    assert!(
        source.account_history(&own, 50).unwrap().is_empty(),
        "retained plaintext and signed proof do not override revoked indexed eligibility"
    );
    assert!(export().0.is_empty());
    assert_eq!(
        source.received_files.lock().unwrap().body_reads(),
        before,
        "revoked selectors must be rejected before body hydration"
    );
    source
        .received_files
        .lock()
        .unwrap()
        .record_file_with_reception(&entry, Some(&proof), None)
        .unwrap();
    assert_eq!(
        source.received_files.lock().unwrap().revision(),
        transcript_revision
    );
    assert_eq!(
        source.account_history(&own, 50).unwrap().len(),
        1,
        "eligibility alone invalidates the empty ready history"
    );
    assert_eq!(
        export().0.len(),
        1,
        "eligibility alone invalidates the empty archive"
    );
}

#[test]
fn indexed_archive_interrupted_retirement_cannot_reuse_partial_ready_index() {
    let (_dir, source, receiver) = sibling_nodes();
    let own = source.account_id();
    let host = account_conversation_id(&own, &own);
    for n in 1u64..=300 {
        let mut id = [0; 32];
        id[24..].copy_from_slice(&n.to_be_bytes());
        let envelope =
            crate::node::DmEnvelope::new(own.clone(), own.clone(), id, b"retained".to_vec());
        source
            .sentlog
            .lock()
            .unwrap()
            .record(host, n, n, &envelope.encode())
            .unwrap();
    }
    let public = receiver.identity.public();
    source
        .prepare_account_export(&public, None, true, false, AccountSyncVersion::V2)
        .unwrap();
    source.storage.database().transaction(|c| {
        c.execute_batch("CREATE TEMP TABLE archive_fault_count(n INTEGER NOT NULL); INSERT INTO archive_fault_count VALUES(0);
CREATE TEMP TRIGGER fail_second_archive_retirement BEFORE DELETE ON account_archive_rows WHEN (SELECT n FROM archive_fault_count)>=128 BEGIN SELECT RAISE(ABORT,'interrupted retirement'); END;
CREATE TEMP TRIGGER count_archive_retirement AFTER DELETE ON account_archive_rows BEGIN UPDATE archive_fault_count SET n=n+1; END;")?;
        Ok(())
    }).unwrap();
    assert!(
        source
            .prepare_account_export(&public, None, false, false, AccountSyncVersion::V2)
            .is_err()
    );
    source.storage.database().transaction(|c| {
        c.execute_batch("DROP TRIGGER fail_second_archive_retirement; DROP TRIGGER count_archive_retirement; DROP TABLE archive_fault_count;")?;
        Ok(())
    }).unwrap();
    source
        .prepare_account_export(&public, None, true, false, AccountSyncVersion::V2)
        .unwrap();
    let retained: i64 = source
        .storage
        .database()
        .read(|c| {
            Ok(
                c.query_row("SELECT count(*) FROM account_archive_rows", [], |r| {
                    r.get(0)
                })?,
            )
        })
        .unwrap();
    assert_eq!(
        retained, 300,
        "an interrupted old generation must be rebuilt before reuse"
    );
}

#[test]
fn indexed_file_eligibility_waits_for_late_signed_proof_after_warm_reopen() {
    use crate::{
        discovery::Announce,
        eventlog::{Event, EventKind},
        identity::device::DeviceIdentity,
        node::received_log::ReceivedEntry,
    };
    let dir = tempfile::tempdir().unwrap();
    let sender = DeviceIdentity::generate();
    let sender_account = Account::generate();
    let proof = Announce::new_with_account(&sender, &sender_account, "Sender", 9);
    let identity = DeviceIdentity::generate();
    let secrets = identity.secret_bytes();
    let account = Account::generate();
    let account_secret = account.secret_bytes();
    let open = || {
        crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::from_secret_bytes(secrets.0, secrets.1),
            Account::from_secret_bytes(account_secret),
            &proof,
        )
        .0
    };
    let node = open();
    let conversation =
        crate::node::conversation::dm_conversation_id(&sender.public(), &node.identity.public());
    let host = account_conversation_id(&sender_account.account_id(), &node.account_id());
    let manifest = crate::file::FileManifest {
        name: "late-proof.txt".into(),
        size: 0,
        mime: "text/plain".into(),
        checksum: crate::file::file_checksum(&[]),
        file_key: [6; 32],
        file_conv: ConversationId::new([99; 32]),
        chunk_count: 1,
    };
    let event = Event::new(
        &sender,
        conversation,
        1,
        vec![],
        1,
        100,
        EventKind::FileManifest,
        crate::dm::seal(
            &sender,
            &node.identity.public().x25519_pub,
            &manifest.encode(),
        )
        .unwrap(),
    );
    let row = ReceivedEntry {
        event_id: event.id,
        conversation: host,
        from: sender.user_id(),
        wall_clock: 100,
        plaintext: manifest.encode(),
    };
    node.received_files
        .lock()
        .unwrap()
        .record(
            row.conversation,
            row.from.clone(),
            row.wall_clock,
            &row.plaintext,
            row.event_id,
        )
        .unwrap();
    drop(node);
    let node = open();
    let before = node.received_files.lock().unwrap().body_reads();
    let revision = node.received_files.lock().unwrap().revision();
    assert!(
        node.account_history(&sender_account.account_id(), 50)
            .unwrap()
            .is_empty(),
        "an unproven retained selector must not become visible"
    );
    assert_eq!(node.received_files.lock().unwrap().body_reads(), before);
    node.log.lock().unwrap().append_durable(event).unwrap();
    node.process_file_events(conversation);
    assert_eq!(node.received_files.lock().unwrap().revision(), revision);
    assert_eq!(
        node.account_history(&sender_account.account_id(), 50)
            .unwrap()
            .len(),
        1,
        "late authenticated proof must install eligibility for the existing ordinal"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_notifications_do_not_restart_sibling_history() {
    let (_dir, source, receiver) = sibling_nodes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let count = count.clone();
        move |_, phase| {
            if phase.starts_with("history_begin ") {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }));
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    receiver.account_sync_notify.notify_one();
    let worker = tokio::spawn(receiver.clone().run_account_history_loop_with_tick(None));
    tokio::time::timeout(Duration::from_secs(15), async {
        while count.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = count.load(std::sync::atomic::Ordering::SeqCst);
    for _ in 0..4 {
        receiver.account_sync_notify.notify_one();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    assert_eq!(
        count.load(std::sync::atomic::Ordering::SeqCst),
        before,
        "local publication must not manufacture remote history demand"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn historical_sibling_route_is_parked_until_private_authentication() {
    let (dir, source, receiver) = sibling_nodes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let own = receiver.signed_announce("receiver", 12345);
    std::fs::create_dir_all(dir.path().join("receiver-privacy")).unwrap();
    receiver
        .configure_privacy(
            &dir.path().join("receiver-privacy"),
            "pw",
            &own,
            Arc::new(crate::discovery::visibility::DiscoveryVisibility::new(true)),
        )
        .unwrap();
    sibling_peer(&receiver, &source, address);
    receiver.cache_discovered_peers().unwrap();
    receiver
        .roster
        .lock()
        .unwrap()
        .forget(&source.identity.public());
    assert!(
        receiver.routing_peer(&source.user_id()).is_some(),
        "fixture retains historical route"
    );
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let attempts = attempts.clone();
        move |_, phase| {
            if phase.starts_with("history_begin ")
                || phase.starts_with("page_begin ")
                || phase.starts_with("wake_send_begin")
                || phase == "attachment_selection_begin"
            {
                attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }));
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let history = tokio::spawn(receiver.clone().run_account_history_loop_with_tick(None));
    let wake = tokio::spawn(receiver.clone().run_account_wake_loop());
    for _ in 0..4 {
        receiver.account_sync_notify.notify_one();
        receiver.note_account_local_change();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let parked = attempts.load(std::sync::atomic::Ordering::SeqCst);
    let announce = source.signed_announce("invisible source", address.port());
    receiver
        .remember_peer_with_visibility(
            &source.identity.public(),
            Some(&announce),
            address.ip(),
            false,
        )
        .unwrap();
    assert!(
        receiver.roster.lock().unwrap().peers().is_empty(),
        "private evidence must never fabricate public presence"
    );
    let resumed = tokio::time::timeout(Duration::from_secs(10), async {
        while attempts.load(std::sync::atomic::Ordering::SeqCst) == parked {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    history.abort();
    wake.abort();
    server.abort();
    let _ = history.await;
    let _ = wake.await;
    let _ = server.await;
    assert_eq!(
        parked, 0,
        "historical-only route must not dispatch bulk or wake work"
    );
    resumed.expect("private authentication resumes receiver demand without a periodic tick");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn initial_attachment_selection_failure_retries_locally_without_history_restart() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let (_dir, source, receiver, _) = manifest_only_attachment_fixture(9).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let mut previous = initial_sync_status(source.user_id());
    previous.pending_attachments = 9;
    receiver.set_account_sync_status(source.user_id(), previous);
    let fail_once = Arc::new(AtomicBool::new(true));
    let requests = Arc::new(AtomicUsize::new(0));
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let fail_once = fail_once.clone();
        let requests = requests.clone();
        move |_, event| {
            if event.starts_with("history_begin ") {
                requests.fetch_add(1, Ordering::SeqCst);
            }
            if event == "attachment_selection_begin" && fail_once.swap(false, Ordering::SeqCst) {
                panic!("injected one-shot local selection failure");
            }
        }
    }));
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let worker = tokio::spawn(receiver.clone().run_account_history_loop_with_tick(None));
    let result = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            if receiver.device_sync_status().iter().any(|status| {
                status.phase == SyncPhase::Error
                    && status.pending_attachments == 9
                    && status
                        .error
                        .as_deref()
                        .is_some_and(|error| error.starts_with("local attachment selection"))
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        loop {
            if receiver.device_sync_status().iter().any(|status| {
                status.phase == SyncPhase::WaitingForFiles
                    && status.pending_attachments == 9
                    && status.error.is_none()
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    result.expect("retained local selection must diagnose and recover on its own deadline");
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "attachment recovery must not restart source history"
    );
}

#[tokio::test]
async fn bounded_attachment_handoff_keeps_exact_total_and_rotates_past_page() {
    use crate::node::media_store::PRESENCE_READS;
    let (_dir, source, _receiver, _) = manifest_only_attachment_fixture(257).await;
    PRESENCE_READS.set(0);
    let first = source
        .select_sibling_attachment_page(None, HashSet::new(), false)
        .unwrap();
    assert_eq!(first.total, 257);
    assert_eq!(PRESENCE_READS.get(), 9, "eight pages and one tail lookup");
    assert_eq!(first.files.len(), 256);
    let next = source
        .select_sibling_attachment_page(first.after, HashSet::new(), false)
        .unwrap();
    assert_eq!(next.total, 257);
    assert_eq!(next.files.len(), 1);
    assert!(!first.files.iter().any(|item| next.files.contains(item)));
}

#[tokio::test]
async fn attachment_recall_context_is_shared_only_within_one_selection() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (_dir, source, _receiver, files) = manifest_only_attachment_fixture(3).await;
    let constructions = Arc::new(AtomicUsize::new(0));
    let observed = constructions.clone();
    *source.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
        if phase == "attachment_recall_context_begin" {
            observed.fetch_add(1, Ordering::SeqCst);
        }
    }));
    let expected: Vec<_> = files.iter().map(|(file, _)| (*file, false)).collect();
    let first = source
        .select_sibling_attachment_page(None, HashSet::new(), false)
        .unwrap();
    assert_eq!(first.total, 3);
    assert_eq!(first.files.into_iter().collect::<Vec<_>>(), expected);
    let first_count = constructions.swap(0, Ordering::SeqCst);
    let second = source
        .select_sibling_attachment_page(None, HashSet::new(), false)
        .unwrap();
    assert_eq!(second.total, 3);
    assert_eq!(second.files.into_iter().collect::<Vec<_>>(), expected);
    let second_count = constructions.swap(0, Ordering::SeqCst);
    for (file, path) in &files {
        restore_attachment_bytes(&source, *file, path);
    }
    let ready = source
        .select_sibling_attachment_page(None, HashSet::new(), false)
        .unwrap();
    assert_eq!(ready.total, 0);
    assert!(ready.files.is_empty());
    let ready_count = constructions.load(Ordering::SeqCst);
    *source.account_client_test_hook.lock().unwrap() = None;
    assert_eq!(
        ready_count, 0,
        "managed bytes must avoid recall preparation"
    );
    assert_eq!(
        first_count, 1,
        "three real media-missing manifests must share one known-account preparation"
    );
    assert_eq!(
        second_count, 1,
        "the next selection must build fresh context"
    );
}

#[tokio::test]
async fn attachment_recall_context_read_failure_is_not_empty_selection() {
    let (_dir, source, receiver, _) = manifest_only_attachment_fixture(1).await;
    // No host tasks run in this fixture. Fail the actual account-route SELECT,
    // then restore its table before assessing either outcome.
    source
        .storage
        .database()
        .transaction(|c| {
            c.execute_batch(
                "ALTER TABLE transcript_first_routes RENAME TO attachment_recall_test_routes",
            )?;
            Ok(())
        })
        .unwrap();
    assert!(source.account_private_sibling_current(&receiver.identity.public()));
    let absent =
        source.attachment_for_sibling(ConversationId::new([97; 32]), &receiver.identity.public());
    assert!(
        matches!(absent, Ok(None)),
        "a missing file must not enumerate account routes"
    );
    let failed = source.select_sibling_attachment_page(None, HashSet::new(), false);
    source
        .storage
        .database()
        .transaction(|c| {
            c.execute_batch(
                "ALTER TABLE attachment_recall_test_routes RENAME TO transcript_first_routes",
            )?;
            Ok(())
        })
        .unwrap();
    assert!(
        failed.is_err(),
        "failed account-route reads cannot mean no missing files"
    );
    let recovered = source
        .select_sibling_attachment_page(None, HashSet::new(), false)
        .unwrap();
    assert_eq!(recovered.total, 1);
    assert_eq!(recovered.files.len(), 1);
}

#[tokio::test]
async fn attachment_recall_context_keeps_per_file_recall_and_eligibility_live() {
    let (_dir, source, _receiver, files) = manifest_only_attachment_fixture(2).await;
    let context = source.account_file_recall_context().unwrap();
    let file = files[0].0;
    let untouched = files[1].0;
    assert!(!source.account_file_recalled_with(file, &context).unwrap());
    let header = source
        .received_files
        .lock()
        .unwrap()
        .file_headers(&file, None, Default::default())
        .unwrap()
        .rows
        .remove(0);
    let row = source
        .received_files
        .lock()
        .unwrap()
        .row_by_ordinal(header.ordinal)
        .unwrap()
        .unwrap();
    source
        .recalls
        .lock()
        .unwrap()
        .record(row.conversation, row.event_id, 42)
        .unwrap();
    assert!(
        source.account_file_recalled_with(file, &context).unwrap(),
        "a context must not cache the preceding negative recall decision"
    );
    assert!(
        !source
            .account_file_recalled_with(untouched, &context)
            .unwrap()
    );
    let revision = context.file_book.begin_reconcile().unwrap();
    context.file_book.stage_revoke(header.ordinal).unwrap();
    context.file_book.finish_reconcile(revision).unwrap();
    let before = source.received_files.lock().unwrap().body_reads();
    assert!(
        !source.account_file_recalled_with(file, &context).unwrap(),
        "revoked indexed eligibility must be checked on every per-file lookup"
    );
    assert_eq!(
        source.received_files.lock().unwrap().body_reads(),
        before,
        "revoked rows must remain excluded before plaintext hydration"
    );
    assert!(
        !source.account_file_recalled(file).unwrap(),
        "the standalone final-publication wrapper retains fresh checks"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_attachment_terminal_cannot_decrement_replacement_handoff() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    let (_dir, source, receiver, files) = manifest_only_attachment_fixture(2).await;
    restore_attachment_bytes(&source, files[0].0, &files[0].1);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let (entered, ready) = tokio::sync::oneshot::channel();
    let entered = std::sync::Mutex::new(Some(entered));
    let (release, released) = std::sync::mpsc::channel();
    let released = std::sync::Mutex::new(released);
    let held = Arc::new(AtomicBool::new(false));
    let handoff_generation = Arc::new(AtomicU64::new(0));
    let terminal_generation = Arc::new(AtomicU64::new(0));
    let (consumed, consumption) = tokio::sync::oneshot::channel();
    let consumed = std::sync::Mutex::new(Some(consumed));
    let terminal_witness = Arc::new(std::sync::Mutex::new(None::<String>));
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let held = held.clone();
        let handoff_generation = handoff_generation.clone();
        let terminal_generation = terminal_generation.clone();
        let terminal_witness = terminal_witness.clone();
        move |_, event| {
            if let Some(record) = event.strip_prefix("attachment_stale_terminal ") {
                let values: std::collections::HashMap<_, _> = record
                    .split_whitespace()
                    .map(|value| value.split_once('=').unwrap())
                    .collect();
                let generation: u64 = values["generation"].parse().unwrap();
                if generation == terminal_generation.load(Ordering::SeqCst)
                    && let Some(sender) = consumed.lock().unwrap().take()
                {
                    // Retain one bounded causal record independently of the
                    // channel, so timeout evidence identifies the missing phase.
                    *terminal_witness.lock().unwrap() = Some(record.chars().take(512).collect());
                    sender
                        .send((
                            generation,
                            values["replacement"].parse::<u64>().unwrap(),
                            values["total_before"].parse::<usize>().unwrap(),
                            values["total_after"].parse::<usize>().unwrap(),
                            values["status_before"].to_string(),
                            values["status_after"].to_string(),
                        ))
                        .unwrap();
                }
            }
            if let Some(handoff) = event.strip_prefix("attachment_handoff_published generation=") {
                let (generation, _) = handoff.split_once(" pending=").unwrap();
                handoff_generation.store(generation.parse().unwrap(), Ordering::SeqCst);
            }
            if let Some(generation) = event.strip_prefix("attachment_terminal_ready generation=")
                && !held.swap(true, Ordering::SeqCst)
            {
                terminal_generation.store(generation.parse().unwrap(), Ordering::SeqCst);
                entered.lock().unwrap().take().unwrap().send(()).unwrap();
                released
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .expect("release committed attachment terminal");
            }
        }
    }));
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let worker = tokio::spawn(receiver.clone().run_account_history_loop_with_tick(None));
    let source_status = || {
        receiver
            .device_sync_status()
            .into_iter()
            .find(|status| status.device_id == source.user_id())
    };
    let preparation = tokio::time::timeout(Duration::from_secs(5), ready).await;
    let result = if matches!(preparation, Ok(Ok(()))) {
        let original_generation = terminal_generation.load(Ordering::SeqCst);
        assert_ne!(
            original_generation, 0,
            "the held terminal must own a published handoff"
        );
        receiver.request_sibling_pull(&source.identity.public());
        tokio::time::timeout(Duration::from_secs(5), async {
            // The old handoff can already report one pending item. Observe
            // the replacement selection's actual publication generation before
            // releasing its predecessor's terminal result. The old active task
            // retains this peer's attachment slot until that release.
            while handoff_generation.load(Ordering::SeqCst) <= original_generation
                || source_status().is_none_or(|status| status.pending_attachments != 1)
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .map_err(|_| "new source comparison did not replace the handoff")
    } else {
        Err("attachment did not reach the held terminal")
    };
    release.send(()).unwrap();
    let mut recovery_phase = "terminal consumption";
    let mut last_status = None;
    let recovered = tokio::time::timeout(Duration::from_secs(5), async {
        let record = consumption.await?;
        recovery_phase = "replacement WaitingForFiles";
        loop {
            last_status = source_status();
            if last_status.as_ref().is_some_and(|status| {
                status.pending_attachments == 1 && status.phase == SyncPhase::WaitingForFiles
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok::<_, tokio::sync::oneshot::error::RecvError>(record)
    })
    .await;
    if recovered.is_err() {
        eprintln!(
            "held attachment timeout phase={recovery_phase} old_generation={} published_generation={} witness={:?} last_status={:?} current_status={:?}",
            terminal_generation.load(Ordering::SeqCst),
            handoff_generation.load(Ordering::SeqCst),
            terminal_witness.lock().unwrap(),
            last_status,
            source_status(),
        );
    }
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    result.expect("new source comparison must replace the handoff while old terminal is held");
    let (old, replacement, before, after, status_before, status_after) = recovered
        .expect("one unavailable local file remains visible after stale terminal retires")
        .expect("the exact old terminal must be consumed against its replacement");
    assert_eq!(old, terminal_generation.load(Ordering::SeqCst));
    assert!(
        replacement > old,
        "the witness must belong to a newer selection"
    );
    assert_eq!(
        (before, after),
        (1, 1),
        "stale terminal consumption must preserve the replacement's exact pending total"
    );
    assert_eq!(
        status_before, status_after,
        "stale terminal consumption must not mutate aggregate pending status"
    );
}

#[tokio::test]
async fn attachment_refill_observes_other_source_bytes_and_settles_without_history() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let (_dir, source, receiver, files) = manifest_only_attachment_fixture(1).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    sibling_peer(&receiver, &source, listener.local_addr().unwrap());
    let empty_page = Arc::new(AtomicBool::new(false));
    let history = Arc::new(AtomicUsize::new(0));
    *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let empty_page = empty_page.clone();
        let history = history.clone();
        move |_, event| {
            if event.starts_with("history_begin ") {
                history.fetch_add(1, Ordering::SeqCst);
            }
            if event == "attachment_refill_ready pending=1 selected=0" {
                empty_page.store(true, Ordering::SeqCst);
            }
        }
    }));
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let worker = tokio::spawn(receiver.clone().run_account_history_loop_with_tick(None));
    let prepared = tokio::time::timeout(Duration::from_secs(5), async {
        while !empty_page.load(Ordering::SeqCst)
            || !receiver.device_sync_status().iter().any(|status| {
                status.document_phase == SyncPhase::UpToDate
                    && status.phase == SyncPhase::WaitingForFiles
            })
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    restore_attachment_bytes(&receiver, files[0].0, &files[0].1);
    tokio::time::pause();
    tokio::time::advance(ATTACHMENT_AVAILABILITY_TTL + RETRY_INTERVAL).await;
    tokio::time::resume();
    let settled =
        tokio::time::timeout(Duration::from_secs(4), async {
            while !receiver.device_sync_status().iter().any(|status| {
                status.pending_attachments == 0 && status.phase == SyncPhase::UpToDate
            }) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    prepared.expect("unavailable candidate must retain a timed local refill");
    settled.expect("a current refill with no missing bytes must settle without new history");
    assert_eq!(history.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn personal_pull_verifies_both_transports_and_refuses_recalled_cards() {
    use crate::node::direct_file::{Authority, Protection};
    let (dir, source, receiver) = sibling_nodes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = reusable_sibling_peer(
        dir.path(),
        &receiver,
        &source,
        listener.local_addr().unwrap(),
    );
    receiver
        .configure_privacy(
            &dir.path().join("receiver"),
            "pw",
            &receiver.signed_announce("receiver", 3333),
            Arc::new(crate::discovery::visibility::DiscoveryVisibility::new(true)),
        )
        .unwrap();
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    for n in [&source, &receiver] {
        n.set_device_sync_category(SyncCategory::Attachments, true)
            .unwrap();
    }
    let auth: Authority = Arc::new(|commit| commit());
    for (i, mode) in [
        Some(Protection::Encrypted),
        Some(Protection::Plaintext),
        None,
        Some(Protection::Encrypted),
    ]
    .into_iter()
    .enumerate()
    {
        let path = dir.path().join(format!("original{i}"));
        let bytes = vec![i as u8; 524303];
        std::fs::write(&path, &bytes).unwrap();
        let (id, file) = source
            .enqueue_file_to_account(&source.account_id(), &path, crate::file::FileKind::File)
            .await
            .unwrap();
        std::fs::remove_file(path).unwrap();
        receiver
            .pull_account_history_page(&peer, None, [0; 32])
            .await
            .unwrap();
        assert!(!receiver.media.contains(file));
        if i == 0 {
            assert_eq!(receiver.personal_download_limit(), Some(50));
            let rev = receiver.device_sync_policy_snapshot().1;
            receiver
                .set_device_label(crate::node::DeviceLabel {
                    label: " Desk ".into(),
                    share_label: false,
                })
                .unwrap();
            assert_eq!(receiver.device_sync_policy_snapshot().1, rev);
            receiver.set_personal_download_limit(Some(0)).unwrap();
            assert_eq!(receiver.device_label().label, "Desk");
            assert_eq!(
                receiver.device_hostnames().unwrap()[&receiver.user_id()],
                "Desk"
            );
            assert_eq!(
                receiver
                    .select_sibling_attachment_page(None, HashSet::new(), false)
                    .unwrap()
                    .total,
                0
            );
            assert!(
                receiver
                    .personal_download_request(file, Some(true))
                    .unwrap()
            );
            assert_eq!(
                receiver
                    .select_sibling_attachment_page(None, HashSet::new(), false)
                    .unwrap()
                    .total,
                1
            );
        }
        assert!(
            receiver
                .direct_device_label(&source.account_id(), &source.user_id(), Some(file))
                .await
                .is_ok()
        );
        if i == 3 {
            source
                .recall_account(&source.account_id(), id)
                .await
                .unwrap();
            assert!(
                receiver
                    .direct_device_label(&source.account_id(), &source.user_id(), Some(file))
                    .await
                    .is_err()
            );
            assert!(
                receiver
                    .download_personal_file(file, mode, auth.clone())
                    .await
                    .is_err()
            );
            assert!(!receiver.media.contains(file));
        } else {
            receiver
                .download_personal_file(file, mode, auth.clone())
                .await
                .unwrap();
            assert!(!receiver.personal_download_request(file, None).unwrap());
            let saved = dir.path().join(format!("copy{i}"));
            receiver.save_directory_archive(file, &saved).unwrap();
            assert_eq!(std::fs::read(saved).unwrap(), bytes);
        }
    }
    server.abort();
}

#[tokio::test]
async fn account_sync_crossed_phone_copy_replays_once_on_worker_start() {
    use crate::eventlog::event::{Event, EventKind};
    use crate::node::{
        conversation::dm_conversation_id, dm_envelope::DmEnvelope, message::MessageBody,
    };
    let (_dir, a, b) = sibling_nodes();
    let (pc, phone) = if a.user_id() < b.user_id() {
        (a, b)
    } else {
        (b, a)
    };
    let contact = "d".repeat(32);
    let conv = dm_conversation_id(&pc.identity.public(), &phone.identity.public());
    pc.dm_ratchet
        .lock()
        .unwrap()
        .encrypt(&pc.identity, &phone.identity.public(), b"prior")
        .unwrap();
    let body = DmEnvelope::new(
        pc.account_id(),
        contact.clone(),
        [7; 32],
        MessageBody::new(b"sent on phone".to_vec(), None).encode(),
    )
    .encode();
    let wire = phone
        .dm_ratchet
        .lock()
        .unwrap()
        .encrypt(&phone.identity, &pc.identity.public(), &body)
        .unwrap();
    let event = Event::new(
        &phone.identity,
        conv,
        1,
        vec![],
        1,
        100,
        EventKind::Message,
        wire,
    );
    pc.log.lock().unwrap().append_durable(event).unwrap();
    drop(phone);
    let worker = tokio::spawn(pc.clone().run_account_history_loop());
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while pc.account_history(&contact, 10).unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("reopen retained copy without a new network event");
    worker.abort();
    let _ = worker.await;
    pc.emit_new_messages(conv);
    assert_eq!(pc.account_history(&contact, 10).unwrap().len(), 1);
}
