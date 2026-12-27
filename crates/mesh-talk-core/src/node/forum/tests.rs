use super::*;
use crate::{
    discovery::DiscoveryVisibility,
    identity::{account::Account, device::DeviceIdentity},
    node::test_support::node_with_files,
};
use std::{net::Ipv4Addr, path::Path};
use tokio::net::TcpListener;

fn participant(
    dir: &Path,
    identity: DeviceIdentity,
    account: Account,
    own: &Announce,
    other: &Announce,
) -> (Arc<Node>, Arc<std::sync::atomic::AtomicBool>) {
    let (node, _, _) = node_with_files(dir, identity, account, other);
    node.configure_privacy(
        dir,
        "pw",
        own,
        Arc::new(DiscoveryVisibility::with_inventory(true, || {
            vec![LanInterface {
                address: Ipv4Addr::LOCALHOST.into(),
                prefix: 8,
                index: Some(1),
            }]
        })),
    )
    .unwrap();
    let unlocked = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let host = unlocked.clone();
    node.set_forum_host_guard(move || host.load(std::sync::atomic::Ordering::Acquire));
    (node, unlocked)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn routed_scope_edits_notify_one_registered_reader_and_revoke_live_reads() {
    let a_socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let b_socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (ak, bk) = (DeviceIdentity::generate(), DeviceIdentity::generate());
    let (ac, bc) = (Account::generate(), Account::generate());
    let a = Announce::new_with_account(&ak, &ac, "a", a_socket.local_addr().unwrap().port());
    let b = Announce::new_with_account(&bk, &bc, "b", b_socket.local_addr().unwrap().port());
    let adir = tempfile::tempdir().unwrap();
    let bdir = tempfile::tempdir().unwrap();
    let (author, _) = participant(adir.path(), ak, ac, &a, &b);
    let (reader, _) = participant(bdir.path(), bk, bc, &b, &a);
    {
        let mut roster = reader.roster.lock().unwrap();
        roster.forget(&a.public());
        let relay = SocketAddr::from((Ipv4Addr::LOCALHOST, a.tcp_port));
        roster.update_relayed(&a, relay, &b.user_id);
        roster.set_directory_expiry(
            &a.user_id,
            relay,
            Instant::now() + Duration::from_secs(15),
            u64::MAX,
        );
    }
    assert!(reader.forum_peers().is_empty());
    // The direct addresses have only routed-query evidence. A loopback
    // TCP socket by itself must never be promoted to a physical LAN proof.
    for (node, other) in [(&author, &b), (&reader, &a)] {
        let mut roster = node.roster.lock().unwrap();
        roster.forget(&other.public());
        roster.update_routed(other, Ipv4Addr::LOCALHOST.into(), &node.user_id());
    }
    let a_server = tokio::spawn(author.clone().run_inbound_connections_for_test(a_socket));
    let b_server = tokio::spawn(reader.clone().run_inbound_connections_for_test(b_socket));
    let notify_node = author.clone();
    let notifier = tokio::spawn(async move { notify_node.run_forum_catalog_notifications().await });
    author.nearby_set_sharing_if(true, |f| f()).await.unwrap();
    let device = a.user_id.clone();
    assert_eq!(reader.forum_peers(), vec![device.clone()]);
    assert!(reader.forum_connect(&device).await.unwrap().is_none());
    author
        .nearby_set_sharing_scope_if(ForumSharingScope::AllEligible, |f| f())
        .await
        .unwrap();
    let (_, mut legacy) = reader.forum_open(&device, false).await.unwrap();
    legacy.send(forum::PROBE).await.unwrap();
    assert!(
        legacy.recv().await.is_err(),
        "v1 retains its physical LAN admission"
    );
    let mut hints = reader.forum_reader().unwrap().subscribe();
    let id = [31; 16];
    author
        .nearby_write(Some(id), Some(0), Some("initial"))
        .unwrap();
    reader.refresh_forum_peer(&device).await.unwrap();
    let (jpeg, body) = multi_chunk_forum_photo();
    author
        .nearby_write_with_images(Some(id), Some(1), Some(&body), std::slice::from_ref(&jpeg))
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), hints.recv())
            .await
            .unwrap()
            .unwrap(),
        device
    );
    reader.refresh_forum_peer(&device).await.unwrap();
    reader.fetch_forum_body(&device, id).await.unwrap();
    assert_eq!(
        reader
            .nearby_cached_entry(&device, id)
            .unwrap()
            .unwrap()
            .body,
        body
    );
    assert_eq!(
        reader.forum_store.replica_images(&body).unwrap(),
        vec![jpeg]
    );
    assert!(
        author
            .forum_store
            .page_for_reader(None, false)
            .unwrap()
            .is_empty()
    );
    assert!(author.forum_store.changed(&[(id, 1)]).unwrap().is_empty());
    drop(hints);
    let (_, mut channel) = reader.forum_connect(&device).await.unwrap().unwrap();
    author
        .nearby_set_sharing_scope_if(ForumSharingScope::Lan, |f| f())
        .await
        .unwrap();
    channel
        .send(&Request::Page { before: None }.encode().unwrap())
        .await
        .unwrap();
    assert!(channel.recv().await.is_err());
    author
        .nearby_set_sharing_scope_if(ForumSharingScope::AllEligible, |f| f())
        .await
        .unwrap();
    author.set_physical_lan_only(true).await;
    assert!(reader.forum_connect(&device).await.unwrap().is_none());
    reader.set_physical_lan_only(true).await;
    assert!(reader.forum_peers().is_empty());
    for worker in [a_server, b_server, notifier] {
        worker.abort();
        let _ = worker.await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_lan_reads_recheck_authority_and_conditional_status() {
    let author_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let reader_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let author_dir = tempfile::tempdir().unwrap();
    let reader_dir = tempfile::tempdir().unwrap();
    let (author_key, reader_key) = (DeviceIdentity::generate(), DeviceIdentity::generate());
    let (author_account, reader_account) = (Account::generate(), Account::generate());
    let author_proof = Announce::new_with_account(
        &author_key,
        &author_account,
        "a",
        author_listener.local_addr().unwrap().port(),
    );
    let reader_proof = Announce::new_with_account(
        &reader_key,
        &reader_account,
        "b",
        reader_listener.local_addr().unwrap().port(),
    );
    let (author, _) = participant(
        author_dir.path(),
        author_key,
        author_account,
        &author_proof,
        &reader_proof,
    );
    let (reader, _reader_unlocked) = participant(
        reader_dir.path(),
        reader_key,
        reader_account,
        &reader_proof,
        &author_proof,
    );
    author
        .nearby_set_sharing_if(true, |commit| commit())
        .await
        .unwrap();
    author.nearby_write(None, None, Some("original")).unwrap();
    let id = author.forum_store.page(None).unwrap()[0].1.post_id;
    let (device_secret, transport_secret) = author.identity.secret_bytes();
    let account_secret = author.account.secret_bytes();
    author.close_profile().unwrap();
    let (author, author_unlocked) = participant(
        author_dir.path(),
        DeviceIdentity::from_secret_bytes(device_secret, transport_secret),
        Account::from_secret_bytes(account_secret),
        &author_proof,
        &reader_proof,
    );
    let author_id = author.user_id();
    assert_eq!(reader.forum_peers(), vec![author_id.clone()]);
    use crate::node::OptionalFeature;
    let old = reader.forum_reader().unwrap();
    let mut changes = old.subscribe();
    reader.set_optional_feature(OptionalFeature::Forum, false);
    assert!(reader.forum_peers().is_empty());
    assert_eq!(reader.moment_peers(), vec![author_id.clone()]);
    reader.set_optional_feature(OptionalFeature::Forum, true);
    assert!(old.peers().is_empty());
    assert!(old.refresh(&author_id).await.is_err());
    assert!(old.fetch_body(&author_id, [1; 16]).await.is_err());
    assert!(old.refresh_favorites(&author_id).await.is_err());
    reader
        .forum_reader()
        .unwrap()
        .refresh_favorites(&author_id)
        .await
        .unwrap();
    assert!(matches!(
        changes.recv().await,
        Err(tokio::sync::broadcast::error::RecvError::Closed)
    ));
    assert_eq!(reader.forum_peers(), vec![author_id.clone()]);
    let lease = author.feature_lease(OptionalFeature::Forum).unwrap();
    author.set_optional_feature(OptionalFeature::Forum, false);
    assert!(author.feature_lease(OptionalFeature::Forum).is_none());
    assert!(author.feature_enabled(OptionalFeature::Drive));
    let (reply, ()) = tokio::join!(
        async {
            let mut channel = reader.forum_open(&author_id, false).await.unwrap().1;
            channel.send(forum::PROBE_V2).await.unwrap();
            channel.recv().await
        },
        async {
            let (stream, _) = author_listener.accept().await.unwrap();
            let channel = author.privacy_accept(stream).await.unwrap();
            author.serve_connection(channel).await;
        }
    );
    assert!(reply.is_err());
    author.set_optional_feature(OptionalFeature::Forum, true);
    assert!(lease.has_changed().unwrap());
    let cold_open = Instant::now();
    assert!(reader.nearby_page(0).unwrap().0.is_empty());
    let cold_open = cold_open.elapsed();
    // A peer on a previous application version sees only the opaque probe.
    let (unsupported, ()) = tokio::join!(reader.refresh_forum_peer(&author_id), async {
        for probe in [forum::PROBE_V2, forum::PROBE] {
            let (stream, _) = author_listener.accept().await.unwrap();
            let mut channel = author.privacy_accept(stream).await.unwrap();
            assert_eq!(channel.recv().await.unwrap(), probe);
            channel.send(b"unsupported").await.unwrap();
            assert!(channel.recv().await.is_err());
        }
    });
    assert_eq!(unsupported.unwrap(), None);
    // A legacy LAN author rejects the v2 probe but can still serve an index
    // over a fresh pinned v1 connection.
    let (legacy, ()) = tokio::join!(reader.refresh_forum_peer(&author_id), async {
        let (stream, _) = author_listener.accept().await.unwrap();
        let mut channel = author.privacy_accept(stream).await.unwrap();
        assert_eq!(channel.recv().await.unwrap(), forum::PROBE_V2);
        drop(channel);
        let (stream, _) = author_listener.accept().await.unwrap();
        let mut channel = author.privacy_accept(stream).await.unwrap();
        assert_eq!(channel.recv().await.unwrap(), forum::PROBE);
        channel.send(forum::SUPPORTED).await.unwrap();
        assert!(matches!(
            Request::decode(&channel.recv().await.unwrap()),
            Some(Request::Page { before: None })
        ));
        channel
            .send(&Response::Page(vec![]).encode().unwrap())
            .await
            .unwrap();
    });
    assert_eq!(legacy.unwrap(), None);
    let frames = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let started = Instant::now();
    let (first, ()) = tokio::join!(reader.refresh_forum_peer(&author_id), async {
        let (stream, _) = author_listener.accept().await.unwrap();
        let mut ch = author.privacy_accept(stream).await.unwrap();
        let frames = frames.clone();
        let bytes = bytes.clone();
        ch.set_test_frame_observer(Arc::new(move |_, plaintext| {
            frames.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // The secure frame contributes a four-byte length and 16-byte Noise tag.
            bytes.fetch_add(20 + plaintext.len(), std::sync::atomic::Ordering::Relaxed);
        }));
        author.serve_connection(ch).await;
    });
    assert_eq!(first.unwrap(), None);
    // V2 adds one permission-index request and reply on the existing link.
    assert_eq!(frames.load(std::sync::atomic::Ordering::Relaxed), 6);
    assert_eq!(reader.forum_readers.available_permits(), 2);
    eprintln!(
        "forum loopback cold local snapshot {cold_open:?}, one-summary refresh {:?}, {} encrypted application bytes",
        started.elapsed(),
        bytes.load(std::sync::atomic::Ordering::Relaxed)
    );
    let server = tokio::spawn(
        author
            .clone()
            .run_inbound_connections_for_test(author_listener),
    );
    assert!(
        reader
            .nearby_cached_entry(&author_id, id)
            .unwrap()
            .is_none()
    );
    reader.fetch_forum_body(&author_id, id).await.unwrap();
    assert_eq!(
        reader
            .nearby_cached_entry(&author_id, id)
            .unwrap()
            .unwrap()
            .body,
        "original"
    );

    // A different device with B's verified cached copy cannot serve A's original.
    let reader_server = tokio::spawn(
        reader
            .clone()
            .run_inbound_connections_for_test(reader_listener),
    );
    reader
        .nearby_set_sharing_if(true, |commit| commit())
        .await
        .unwrap();
    let (link, mut to_reader) = author
        .forum_connect(&reader.user_id())
        .await
        .unwrap()
        .unwrap();
    let expected = author.forum_store.record(id).unwrap().unwrap().0;
    assert!(matches!(
        author
            .forum_request(
                &link,
                &mut to_reader,
                Request::Body {
                    id,
                    revision: 1,
                    digest: expected.digest
                }
            )
            .await
            .unwrap(),
        Response::Changed
    ));
    drop(to_reader);
    author
        .nearby_write(Some(id), Some(1), Some("updated"))
        .unwrap();
    assert!(matches!(
        reader.fetch_forum_body(&author_id, id).await,
        Err(NodeError::RequestConflict)
    ));
    assert_eq!(
        reader
            .nearby_cached_entry(&author_id, id)
            .unwrap()
            .unwrap()
            .body,
        "original"
    );
    reader.refresh_forum_peer(&author_id).await.unwrap();
    reader.fetch_forum_body(&author_id, id).await.unwrap();
    assert_eq!(
        reader
            .nearby_cached_entry(&author_id, id)
            .unwrap()
            .unwrap()
            .body,
        "updated"
    );

    let (_, mut active) = reader.forum_connect(&author_id).await.unwrap().unwrap();
    author
        .nearby_set_sharing_if(false, |commit| commit())
        .await
        .unwrap();
    active
        .send(&Request::Page { before: None }.encode().unwrap())
        .await
        .unwrap();
    assert!(active.recv().await.is_err());
    drop(active);
    assert_eq!(reader.refresh_forum_peer(&author_id).await.unwrap(), None);
    assert!(reader.fetch_forum_body(&author_id, id).await.is_err());
    assert_eq!(
        reader
            .nearby_cached_entry(&author_id, id)
            .unwrap()
            .unwrap()
            .body,
        "updated"
    );
    for _ in 0..PAGE_SIZE {
        author.nearby_write(None, None, Some("newer post")).unwrap();
    }
    author.nearby_write(Some(id), Some(2), None).unwrap();
    author
        .nearby_set_sharing_if(true, |commit| commit())
        .await
        .unwrap();
    reader.refresh_forum_peer(&author_id).await.unwrap();
    assert!(
        reader
            .nearby_cached_entry(&author_id, id)
            .unwrap()
            .is_none()
    );
    assert_eq!(reader.nearby_posts().unwrap().len(), PAGE_SIZE);
    assert!(
        !reader
            .nearby_posts()
            .unwrap()
            .iter()
            .any(|post| post.id == hex::encode(id))
    );

    let (_, mut active) = reader.forum_connect(&author_id).await.unwrap().unwrap();
    author
        .set_personal_privacy_guarded(Some(&reader.account_id()), true, |commit| commit())
        .await
        .unwrap();
    active
        .send(&Request::Page { before: None }.encode().unwrap())
        .await
        .unwrap();
    assert!(active.recv().await.is_err());
    drop(active);
    author
        .set_personal_privacy_guarded(Some(&reader.account_id()), false, |commit| commit())
        .await
        .unwrap();

    let (_, mut active) = reader.forum_connect(&author_id).await.unwrap().unwrap();
    author_unlocked.store(false, std::sync::atomic::Ordering::Release);
    active
        .send(&Request::Page { before: None }.encode().unwrap())
        .await
        .unwrap();
    assert!(active.recv().await.is_err());
    drop(active);
    author_unlocked.store(true, std::sync::atomic::Ordering::Release);
    let (_, mut active) = reader.forum_connect(&author_id).await.unwrap().unwrap();
    author.network_changes.send_modify(|epoch| *epoch += 1);
    active
        .send(&Request::Page { before: None }.encode().unwrap())
        .await
        .unwrap();
    assert!(active.recv().await.is_err());
    drop(active);

    let (_, mut active) = reader.forum_connect(&author_id).await.unwrap().unwrap();
    author.roster.lock().unwrap().forget(&reader_proof.public());
    author.roster.lock().unwrap().update_unscoped(
        &reader_proof,
        Ipv4Addr::LOCALHOST.into(),
        &author_id,
    );
    let original = author.forum_store.page(None).unwrap().remove(0).1;
    active
        .send(
            &Request::Body {
                id: original.post_id,
                revision: original.revision,
                digest: original.digest,
            }
            .encode()
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(active.recv().await.is_err());
    drop(active);
    assert!(author.forum_peers().is_empty());
    let mut closing = reader.forum_reader().unwrap().subscribe();
    let _ = reader.retire_prepared_sync_views();
    assert!(reader.moments_reader().is_none());
    assert!(matches!(
        closing.recv().await,
        Err(tokio::sync::broadcast::error::RecvError::Closed)
    ));
    server.abort();
    let _ = server.await;
    reader_server.abort();
    let _ = reader_server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_private_snapshot_and_withdrawal() {
    let author_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let reader_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let author_dir = tempfile::tempdir().unwrap();
    let reader_dir = tempfile::tempdir().unwrap();
    let (author_key, reader_key) = (DeviceIdentity::generate(), DeviceIdentity::generate());
    let (author_account, reader_account) = (Account::generate(), Account::generate());
    let author_proof = Announce::new_with_account(
        &author_key,
        &author_account,
        "a",
        author_listener.local_addr().unwrap().port(),
    );
    let reader_proof = Announce::new_with_account(
        &reader_key,
        &reader_account,
        "b",
        reader_listener.local_addr().unwrap().port(),
    );
    let (author, _) = participant(
        author_dir.path(),
        author_key,
        author_account,
        &author_proof,
        &reader_proof,
    );
    let (reader, _reader_unlocked) = participant(
        reader_dir.path(),
        reader_key,
        reader_account,
        &reader_proof,
        &author_proof,
    );

    let server = tokio::spawn(
        author
            .clone()
            .run_inbound_connections_for_test(author_listener),
    );
    let post = |text: &str| {
        author
            .publish_moment(crate::node::MomentBody {
                text: text.into(),
                images: vec![],
            })
            .unwrap()
    };
    post("before");
    let device = author.user_id();
    assert!(reader.refresh_moments(&device).await.is_err());
    let key = (reader.account_id(), reader.user_id());
    author.replace_moment_grants([(key.clone(), "first".into())].into());
    post("after");
    assert!(author.nearby_page(0).unwrap().0.is_empty());
    reader.refresh_moments(&device).await.unwrap();
    let rows = reader.moment_page(0, None).unwrap().0;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].payload.body.text, "after");
    assert!(!rows[0].owned);
    author.replace_moment_grants(Default::default());
    assert!(reader.refresh_moments(&device).await.is_err());
    assert_eq!(reader.moment_page(0, None).unwrap().0.len(), 1);
    author.replace_moment_grants([(key, "second".into())].into());
    post("new");
    reader.refresh_moments(&device).await.unwrap();
    let rows = reader.moment_page(0, None).unwrap().0;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].payload.body.text, "new");
    author.delete_moment(&rows[0].id).unwrap();
    reader.refresh_moments(&device).await.unwrap();
    assert!(reader.moment_page(0, None).unwrap().0.is_empty());
    server.abort();
}

#[test]
fn moments_reject_invalid_bodies_and_reclaim_a_full_page_slot_after_deletion() {
    use crate::node::MomentBody;
    let dir = tempfile::tempdir().unwrap();
    let peer = Announce::new_with_account(
        &DeviceIdentity::generate(),
        &Account::generate(),
        "peer",
        12345,
    );
    let (node, _, _) = node_with_files(
        dir.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &peer,
    );
    let publish = |text: String, images| node.publish_moment(MomentBody { text, images });
    for (text, images) in [
        ("  ".into(), vec![]),
        ("x".repeat(8193), vec![]),
        ("bad encoding".into(), vec!["!".into()]),
        ("not an image".into(), vec!["YQ==".into()]),
        ("too many".into(), vec![String::new(); 3]),
        ("too large".into(), vec!["A".repeat(262145)]),
    ] {
        assert!(publish(text, images).is_err());
    }
    assert!(node.moment_page(0, None).unwrap().0.is_empty());
    for i in 0..64 {
        publish(format!("post {i}"), vec![]).unwrap();
    }
    assert!(publish("overflow".into(), vec![]).is_err());
    let (first, more) = node.moment_page(0, Some("me")).unwrap();
    assert!(more);
    assert_eq!(first.len(), 8);
    assert!(first.iter().all(|post| post.owned));
    let (last, more) = node.moment_page(56, None).unwrap();
    assert!(!more);
    assert_eq!(last.len(), 8);
    assert!(node.moment_page(0, Some("other")).unwrap().0.is_empty());
    node.delete_moment(&first[0].id).unwrap();
    publish("replacement".into(), vec![]).unwrap();
    assert!(publish("still full".into(), vec![]).is_err());
    assert!(node.nearby_page(0).unwrap().0.is_empty());
}

/// Pair two isolated test processes via a trusted control channel carrying only
/// signed public announcements. Set MESH_FORUM_TEST_LOCAL and MESH_FORUM_TEST_PEER
/// to the host IPs, and MESH_FORUM_TEST_ROLE to author or reader.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires two physical hosts and a public announcement exchange"]
async fn physical_forum_exchange() {
    use crate::discovery::announce::{decode, encode};
    use std::io::Write;
    let line = || {
        let mut text = String::new();
        std::io::stdin().read_line(&mut text).unwrap();
        text.trim().to_string()
    };
    let signal = |s: &str| {
        println!("FORUM_TEST {s}");
        std::io::stdout().flush().unwrap();
    };
    let local = std::env::var("MESH_FORUM_TEST_LOCAL")
        .unwrap()
        .parse::<Ipv4Addr>()
        .unwrap();
    let peer = std::env::var("MESH_FORUM_TEST_PEER")
        .unwrap()
        .parse::<Ipv4Addr>()
        .unwrap();
    let role = std::env::var("MESH_FORUM_TEST_ROLE").unwrap();
    let socket = TcpListener::bind((local, 0)).await.unwrap();
    let key = DeviceIdentity::generate();
    let account = Account::generate();
    let own = Announce::new_with_account(
        &key,
        &account,
        "forum-test",
        socket.local_addr().unwrap().port(),
    );
    signal(&hex::encode(encode(&own)));
    let other = decode(&hex::decode(line()).unwrap()).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let (node, _, _) = node_with_files(temp.path(), key, account, &other);
    node.set_forum_host_guard(|| true);
    node.configure_privacy(
        temp.path(),
        "pw",
        &own,
        Arc::new(DiscoveryVisibility::new(true)),
    )
    .unwrap();
    let physical = node.direct_physical_link(
        socket.local_addr().unwrap(),
        SocketAddr::from((peer, other.tcp_port)),
    );
    {
        let mut roster = node.roster.lock().unwrap();
        roster.forget(&other.public());
        if physical {
            roster.update(&other, peer.into(), &node.user_id());
        } else {
            roster.update_routed(&other, peer.into(), &node.user_id());
        }
    }
    let id = [83; 16];
    let server = tokio::spawn(node.clone().run_inbound_connections_for_test(socket));
    if role == "author" {
        node.nearby_write(Some(id), Some(0), Some("physical forum fixture"))
            .unwrap();
        node.nearby_set_sharing_if(true, |f| f()).await.unwrap();
        signal(if physical { "lan" } else { "routed" });
        assert_eq!(line(), "extend");
        node.nearby_set_sharing_scope_if(ForumSharingScope::AllEligible, |f| f())
            .await
            .unwrap();
        signal("ready");
        assert_eq!(line(), "pause");
        node.nearby_set_sharing_if(false, |f| f()).await.unwrap();
        signal("paused");
        assert_eq!(line(), "finish");
    } else {
        assert_eq!(role, "reader");
        let route = line();
        assert_eq!(route, if physical { "lan" } else { "routed" });
        let device = &other.user_id;
        let _ = node.refresh_forum_peer(device).await;
        assert_eq!(node.nearby_page(0).unwrap().0.len(), usize::from(physical));
        signal("extend");
        assert_eq!(line(), "ready");
        node.refresh_forum_peer(device).await.unwrap();
        node.fetch_forum_body(device, id).await.unwrap();
        let post = node.nearby_page(0).unwrap().0.remove(0);
        assert_eq!(
            node.nearby_cached_entry(device, id).unwrap().unwrap().body,
            "physical forum fixture"
        );
        node.nearby_bookmark(device, id).unwrap();
        node.nearby_mark_read(&post.author, id, post.revision)
            .unwrap();
        signal("pause");
        assert_eq!(line(), "paused");
        node.nearby_clear_cache().unwrap();
        let _ = node.refresh_forum_peer(device).await;
        assert!(node.nearby_page(0).unwrap().0.is_empty());
        assert_eq!(
            node.nearby_favorite(&post.author, id)
                .unwrap()
                .unwrap()
                .body
                .as_deref(),
            Some("physical forum fixture")
        );
        signal("finish");
    }
    server.abort();
}

fn choose_reviewed_copy(node: &Node, device: &str, id: [u8; 16], revision: u64, enabled: bool) {
    let post = node
        .nearby_posts()
        .unwrap()
        .into_iter()
        .find(|p| p.device == device && p.id == hex::encode(id))
        .unwrap();
    let mut ticket = [0; 16];
    hex::decode_to_slice(post.carry_ticket.unwrap(), &mut ticket).unwrap();
    node.nearby_choose_carry_if(device, id, revision, enabled, Some(ticket), || true)
        .unwrap();
}

async fn deny_prepared_relay_after_stop(
    carrier: &Node,
    peer: &Node,
    summary: &forum::ForumSummary,
    response: Response,
) {
    let (link, mut channel) = carrier.forum_open(&peer.user_id(), true).await.unwrap();
    let gate = Arc::new(tokio::sync::RwLock::new(()));
    channel.set_io_admission(gate.clone(), Arc::new(|| true));
    let wait = gate.write().await;
    let before = channel.sent_frame_bytes();
    let permit = (
        carrier.forum_store.relay_epoch(),
        carrier
            .privacy
            .generation
            .load(std::sync::atomic::Ordering::Acquire),
    );
    let bytes = response.encode().unwrap();
    {
        let send = link.send_checked(carrier, &mut channel, &bytes, true, Some(permit));
        tokio::pin!(send);
        tokio::select! {
            biased;
            _ = &mut send => panic!("admission gate was bypassed"),
            _ = std::future::ready(()) => {}
        }
        // Deliberately leave the link and sharing epoch valid. Even a second
        // selection of the exact same copy must retire this prepared frame.
        carrier
            .forum_store
            .disable_carry(&summary.certificate.account_ed25519_pub, summary.post_id)
            .unwrap();
        choose_reviewed_copy(
            carrier,
            &crate::identity::device::PublicIdentity::user_id_from(
                &summary.certificate.device_ed25519_pub,
            ),
            summary.post_id,
            summary.revision,
            true,
        );
        assert!(link.authorized(carrier, true));
        drop(wait);
        assert!(send.await.is_err());
    }
    assert_eq!(channel.sent_frame_bytes(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forum_carry_requires_both_choices_and_propagates_signed_changes() {
    let mut nodes = vec![];
    let mut proofs = vec![];
    let mut servers = vec![];
    let root = tempfile::tempdir().unwrap();
    for i in 0..3 {
        let sock = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let key = DeviceIdentity::generate();
        let account = Account::generate();
        let own =
            Announce::new_with_account(&key, &account, "test", sock.local_addr().unwrap().port());
        let (node, _) = participant(
            &root.path().join(i.to_string()),
            key,
            account,
            &own,
            proofs.last().unwrap_or(&own),
        );
        node.nearby_set_sharing_if(true, |f| f()).await.unwrap();
        servers.push(tokio::spawn(
            node.clone().run_inbound_connections_for_test(sock),
        ));
        nodes.push(node);
        proofs.push(own);
    }
    for (i, j) in [(0, 1), (1, 0), (1, 2), (2, 1)] {
        nodes[i].roster.lock().unwrap().update(
            &proofs[j],
            Ipv4Addr::LOCALHOST.into(),
            &nodes[i].user_id(),
        );
    }
    let (a, b, c) = (&nodes[0], &nodes[1], &nodes[2]);
    let id = [49; 16];
    a.nearby_write(Some(id), Some(0), Some("original")).unwrap();
    b.refresh_forum_peer(&a.user_id()).await.unwrap();
    b.nearby_read_author(&a.account_id(), id).await.unwrap();
    b.nearby_bookmark(&a.user_id(), id).unwrap();
    assert!(b.nearby_choose_carry(&a.user_id(), id, 1, true).is_err());
    a.nearby_choose_carry(&a.user_id(), id, 1, true).unwrap();
    b.refresh_forum_peer(&a.user_id()).await.unwrap();
    c.refresh_forum_peer(&b.user_id()).await.unwrap();
    assert!(c.nearby_page(0).unwrap().0.is_empty());
    choose_reviewed_copy(b, &a.user_id(), id, 1, true);
    let (summary, mut proof) = b.forum_store.carry_offers(&b.identity).unwrap().remove(0);
    deny_prepared_relay_after_stop(
        b,
        c,
        &summary,
        Response::Body(Box::new(summary.clone()), "original".into()),
    )
    .await;
    proof[0] ^= 1;
    assert!(
        c.forum_store
            .accept_carry(&summary, &proof, &b.user_id())
            .is_err()
    );
    let (jpeg, updated) = multi_chunk_forum_photo();
    for (rev, text) in [(1, "original"), (2, updated.as_str())] {
        if rev == 2 {
            choose_reviewed_copy(b, &a.user_id(), id, 1, false);
            assert!(b.forum_store.carry_offers(&b.identity).unwrap().is_empty());
            choose_reviewed_copy(b, &a.user_id(), id, 1, true);
            a.nearby_write_with_images(Some(id), Some(1), Some(text), std::slice::from_ref(&jpeg))
                .unwrap();
            b.refresh_forum_peer(&a.user_id()).await.unwrap();
            b.nearby_read_author(&a.account_id(), id).await.unwrap();
            assert_eq!(b.nearby_posts().unwrap()[0].carry, Some(false));
            assert!(b.forum_store.carry_offers(&b.identity).unwrap().is_empty());
            assert!(
                b.forum_store
                    .carried_body(
                        &summary.certificate.account_ed25519_pub,
                        id,
                        &summary.digest
                    )
                    .unwrap()
                    .is_none()
            );
            assert!(b.nearby_favorites(0).unwrap().0[0].post.carry.is_none());
            c.refresh_forum_peer(&b.user_id()).await.unwrap();
            assert_eq!(c.nearby_posts().unwrap()[0].revision, 1);
            choose_reviewed_copy(b, &a.user_id(), id, 2, true);
            let updated = b.forum_store.carry_offers(&b.identity).unwrap().remove(0).0;
            let image = forum::signed_image_manifest(&updated, text)
                .unwrap()
                .remove(0);
            let (link, mut transfer) = c.forum_connect(&b.user_id()).await.unwrap().unwrap();
            let request = |offset| Request::CarriedImage {
                author: updated.certificate.account_ed25519_pub,
                id,
                post_digest: updated.digest,
                digest: image.digest,
                offset,
            };
            assert!(matches!(
                c.forum_request(&link, &mut transfer, request(0)).await,
                Ok(Response::Image(bytes)) if bytes == jpeg[..forum::IMAGE_CHUNK_BYTES]
            ));
            let chunk = b
                .forum_store
                .carried_image(
                    &updated.certificate.account_ed25519_pub,
                    id,
                    &updated.digest,
                    &image.digest,
                    forum::IMAGE_CHUNK_BYTES as u32,
                )
                .unwrap()
                .unwrap();
            deny_prepared_relay_after_stop(b, c, &updated, Response::Image(chunk)).await;
            // Even though the new selection has the same digest, the first
            // connection cannot continue an earlier transfer under it.
            assert!(link.authorized(c, false));
            assert!(
                c.forum_request(
                    &link,
                    &mut transfer,
                    request(forum::IMAGE_CHUNK_BYTES as u32)
                )
                .await
                .is_err()
            );
            a.nearby_set_sharing_if(false, |f| f()).await.unwrap();
        }
        c.refresh_forum_peer(&b.user_id()).await.unwrap();
        let post = c.nearby_page(0).unwrap().0.remove(0);
        assert_eq!(post.author, a.account_id());
        assert_eq!(post.revision, rev);
        assert_eq!(post.carrier, Some(b.user_id()));
        assert!(!c.forum_peers().contains(&post.device));
        assert_eq!(
            c.nearby_read_author(&post.author, id).await.unwrap().body,
            text
        );
    }
    assert_eq!(c.forum_store.replica_images(&updated).unwrap(), vec![jpeg]);
    b.nearby_clear_cache().unwrap();
    assert_eq!(
        b.nearby_favorite(&a.account_id(), id)
            .unwrap()
            .unwrap()
            .post
            .carry,
        Some(true)
    );
    let (page, _) = b.nearby_favorites(0).unwrap();
    assert_eq!(page[0].post.carry, Some(true));
    assert!(page[0].body.is_none());
    b.nearby_stop_saved_carry(&a.account_id(), id).unwrap();
    assert!(b.nearby_favorites(0).unwrap().0[0].post.carry.is_none());
    assert!(b.forum_store.carry_offers(&b.identity).unwrap().is_empty());
    let saved = b.nearby_favorite(&a.account_id(), id).unwrap().unwrap();
    assert_eq!(saved.body.as_deref(), Some(updated.as_str()));
    assert!(saved.post.carry.is_none());
    a.nearby_set_sharing_if(true, |f| f()).await.unwrap();
    b.refresh_forum_peer(&a.user_id()).await.unwrap();
    b.nearby_read_author(&a.account_id(), id).await.unwrap();
    choose_reviewed_copy(b, &a.user_id(), id, 2, true);
    a.nearby_write(Some(id), Some(2), None).unwrap();
    b.refresh_forum_peer(&a.user_id()).await.unwrap();
    c.refresh_forum_peer(&b.user_id()).await.unwrap();
    assert!(c.nearby_page(0).unwrap().0.is_empty());
    b.nearby_remove_bookmark(&a.account_id(), id).unwrap();
    assert!(b.forum_store.carry_offers(&b.identity).unwrap().is_empty());
    for server in servers {
        server.abort();
    }
}

fn multi_chunk_forum_photo() -> (Vec<u8>, String) {
    let mut jpeg = std::io::Cursor::new(Vec::new());
    let pixels = image::RgbImage::from_fn(256, 256, |x, y| {
        let n = (x + y * 256).wrapping_mul(0x9e3779b9).rotate_left(y & 31);
        image::Rgb([n as u8, (n >> 8) as u8, (n >> 16) as u8])
    });
    image::DynamicImage::ImageRgb8(pixels)
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    assert!(jpeg.len() > forum::IMAGE_CHUNK_BYTES);
    use sha2::Digest;
    let digest = hex::encode(sha2::Sha256::digest(&jpeg));
    let body = format!(
        "{}{digest} {}\n\n![photo](mesh-image:{digest})",
        forum::MARKDOWN_PREFIX,
        jpeg.len()
    );
    (jpeg, body)
}

#[test]
fn moments_visible_pages_evictions_and_submission_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let key = DeviceIdentity::generate();
    let account = Account::generate();
    let own = Announce::new_with_account(&key, &account, "owner", 1234);
    let peer = Announce::new_with_account(
        &DeviceIdentity::generate(),
        &Account::generate(),
        "peer",
        1235,
    );
    let (node, _guard) = participant(dir.path(), key, account, &own, &peer);
    let blocked = peer.account_id().unwrap();
    node.privacy
        .state
        .write()
        .unwrap()
        .as_mut()
        .unwrap()
        .policy
        .set_blocked(&blocked, true)
        .unwrap();
    let seed = |author: &str, range: std::ops::Range<u64>| {
        let ids = range.clone().map(|n| n.to_string()).collect::<Vec<_>>();
        let items = range
            .map(|n| {
                (
                    n.to_string(),
                    n,
                    format!(r#"{{"stamp":{n},"text":"ok","images":[]}}"#).into_bytes(),
                )
            })
            .collect();
        node.cache_moments(author, author, &ids, items).unwrap();
        ids
    };
    seed("one", 100..108);
    seed(&blocked, 108..116);
    seed("two", 116..124);
    assert!(node.moment_page(0, None).unwrap().1);
    let (last, more) = node.moment_page(8, None).unwrap();
    assert_eq!(last.len(), 8);
    assert!(!more);
    seed("three", 124..176);
    seed("four", 176..228);
    let old = seed("old", 1..5);
    assert!(
        node.missing_moments("old", "old", &old)
            .unwrap()
            .0
            .is_empty()
    );
    node.cache_moments("four", "four", &[], vec![]).unwrap();
    assert_eq!(node.missing_moments("old", "old", &old).unwrap().0, old);
    let body = crate::node::MomentBody {
        text: "private".into(),
        images: vec![],
    };
    let key = ("a".into(), "d".into());
    node.replace_moment_grants([(key.clone(), "first".into())].into());
    let stale = node.moment_audience().1;
    node.replace_moment_grants([(key, "second".into())].into());
    assert_eq!(
        node.submit_moment(body.clone(), &stale, "r").unwrap(),
        "changed"
    );
    assert!(node.moment_page(0, Some("me")).unwrap().0.is_empty());
    assert_eq!(
        node.submit_moment(body.clone(), &node.moment_audience().1, "r")
            .unwrap(),
        "published"
    );
    node.replace_moment_grants(Default::default());
    assert_eq!(
        node.submit_moment(body, &node.moment_audience().1, "r")
            .unwrap(),
        "alreadyPublished"
    );
    assert_eq!(node.moment_page(0, Some("me")).unwrap().0.len(), 1);
}

mod discussions;
