use super::*;
mod carrier;
use crate::node::discussion::{
    Cursor, Id,
    exchange::{self as wire, Frame, MAX_OFFERS, Scan},
};

fn identity(seed: u8) -> (DeviceIdentity, Account) {
    (
        DeviceIdentity::from_secret_bytes([seed; 32], [seed + 1; 32]),
        Account::from_secret_bytes([seed + 2; 32]),
    )
}
fn observe(node: &Node, peer: &Announce) {
    node.roster
        .lock()
        .unwrap()
        .update(peer, Ipv4Addr::LOCALHOST.into(), &node.user_id());
}
fn choose(n: &Arc<Node>, post: Post, advertise: bool) {
    n.discussion_session()
        .unwrap()
        .set_choices(
            post,
            DiscussionChoices {
                advertise,
                participate: true,
                carry: false,
            },
        )
        .unwrap();
}
fn vote(n: &Arc<Node>, post: Post, intent: u8, liked: bool) {
    let api = n.discussion_session().unwrap();
    let reviewed = api.snapshot(post).unwrap().unwrap().my_heads;
    api.write(
        post,
        [intent; 16],
        &DiscussionIntent::Vote { liked, reviewed },
    )
    .unwrap();
}
fn comment(n: &Arc<Node>, post: Post, intent: u8, reply_to: Option<Id>) -> Id {
    n.discussion_session()
        .unwrap()
        .write(
            post,
            [intent; 16],
            &DiscussionIntent::Comment {
                text: format!("message {intent}"),
                reply_to,
            },
        )
        .unwrap()
}
fn likes(n: &Arc<Node>, post: Post) -> u32 {
    n.discussion_session()
        .unwrap()
        .snapshot(post)
        .unwrap()
        .unwrap()
        .known_likes
}

struct Readers {
    root: tempfile::TempDir,
    post: Post,
    original: mesh_talk_protocol::forum::ForumSummary,
    b: Arc<Node>,
    c: Arc<Node>,
    d: Arc<Node>,
    b_proof: Announce,
    c_proof: Announce,
    server: tokio::task::JoinHandle<()>,
}

async fn close(node: Arc<Node>, listener: Option<tokio::task::JoinHandle<()>>) {
    let prepared = node.retire_prepared_sync_views();
    node.clear_delivery_observations();
    if let Some(task) = listener {
        task.abort();
        if let Err(error) = task.await {
            assert!(error.is_cancelled(), "{error}");
        }
    }
    if let Some(task) = prepared {
        task.await.unwrap();
    }
    tokio::time::timeout(Duration::from_secs(5), node.runtime_work.drain())
        .await
        .unwrap();
    node.close_profile().unwrap();
}

async fn setup() -> Readers {
    let root = tempfile::tempdir().unwrap();
    let mut sockets = Vec::new();
    let mut proofs = Vec::new();
    for seed in [10, 20, 30, 40] {
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (key, account) = identity(seed);
        proofs.push(Announce::new_with_account(
            &key,
            &account,
            "fixture",
            socket.local_addr().unwrap().port(),
        ));
        sockets.push(socket);
    }
    let mut nodes = Vec::new();
    for (i, seed) in [10, 20, 30, 40].into_iter().enumerate() {
        let (key, account) = identity(seed);
        let (node, _) = participant(
            &root.path().join(seed.to_string()),
            key,
            account,
            &proofs[i],
            &proofs[usize::from(i == 0)],
        );
        for (j, proof) in proofs.iter().enumerate() {
            if i != j {
                observe(&node, proof);
            }
        }
        node.nearby_set_sharing_if(true, |f| f()).await.unwrap();
        nodes.push(node);
    }
    let author = nodes.remove(0);
    let publisher = tokio::spawn(
        author
            .clone()
            .run_inbound_connections_for_test(sockets.remove(0)),
    );
    let post = author
        .discussion_session()
        .unwrap()
        .publish(
            [4; 16],
            "offline author",
            &[],
            false,
            Policy {
                audience: Audience::Lan,
                comments: true,
            },
        )
        .unwrap();
    for n in &nodes {
        n.refresh_forum_peer(&proofs[0].user_id).await.unwrap();
        n.discussion_session()
            .unwrap()
            .join(&proofs[0].user_id, post)
            .await
            .unwrap();
        n.nearby_clear_cache().unwrap();
    }
    let original = author.forum_store.record(post.id).unwrap().unwrap().0;
    close(author, Some(publisher)).await;
    let b = nodes.remove(0);
    let server = tokio::spawn(
        b.clone()
            .run_inbound_connections_for_test(sockets.remove(0)),
    );
    Readers {
        root,
        post,
        original,
        b,
        c: nodes.remove(0),
        d: nodes.remove(0),
        b_proof: proofs[1].clone(),
        c_proof: proofs[2].clone(),
        server,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_author_bidirectional_votes_replies_and_no_third_party_exports() {
    let Readers {
        root: _root,
        post,
        b,
        c,
        d,
        server,
        ..
    } = setup().await;
    choose(&b, post, false);
    choose(&c, post, false);
    vote(&b, post, 1, true);
    vote(&c, post, 1, true);
    let original = comment(&b, post, 2, None);
    let api = c.discussion_session().unwrap();
    let peer = b.user_id();
    assert_eq!(
        api.exchange(&peer, Scan::default()).await.unwrap().matched,
        0
    );
    assert_eq!((likes(&b, post), likes(&c, post)), (1, 1));
    choose(&b, post, true);
    let turn = api.exchange(&peer, Scan::default()).await.unwrap();
    assert_eq!((turn.matched, turn.received, turn.pending), (1, 2, false));
    assert!(turn.next.is_none() && turn.bytes < wire::TURN_BYTES);
    assert_eq!((likes(&b, post), likes(&c, post)), (2, 2));
    let reply = comment(&c, post, 2, Some(original));
    b.discussion_session()
        .unwrap()
        .write(
            post,
            [3; 16],
            &DiscussionIntent::Delete { target: original },
        )
        .unwrap();
    vote(&c, post, 3, false);
    let turn = api.exchange(&peer, Scan::default()).await.unwrap();
    assert_eq!(turn.received, 1);
    for n in [&b, &c] {
        assert_eq!(likes(n, post), 1);
        let comments = n
            .discussion_session()
            .unwrap()
            .comments(post, None)
            .unwrap();
        assert!(
            comments
                .iter()
                .any(|r| r.id == original && r.deleted && r.text.is_none())
        );
        assert!(
            comments
                .iter()
                .any(|r| r.id == reply && r.reply_to == Some(original))
        );
    }
    let replay = api.exchange(&peer, Scan::default()).await.unwrap();
    assert_eq!(replay.received, 0);
    assert!(replay.bytes < turn.bytes);
    // A private reader stays silent. After opt-in D gets only B's own
    // records, including the tombstone with no copy of the deleted text.
    assert!(
        d.discussion_session()
            .unwrap()
            .exchange(&peer, Scan::default())
            .await
            .is_err()
    );
    choose(&d, post, false);
    let visitor = d.discussion_session().unwrap();
    visitor.exchange(&peer, Scan::default()).await.unwrap();
    let comments = visitor.comments(post, None).unwrap();
    assert_eq!(comments.len(), 1);
    assert!(comments[0].deleted && comments[0].text.is_none());
    assert_eq!(likes(&d, post), 1);
    server.abort();
    let _ = server.await;
}

// Stop just before asking the exporter for bytes. The reader has committed
// neither evidence nor a cursor at this point.
async fn begin(c: &Arc<Node>, b: &Arc<Node>) -> (Channel, Vec<Id>) {
    let (link, mut channel) = c.forum_open(&b.user_id(), true).await.unwrap();
    link.send(c, &mut channel, wire::PROBE, true).await.unwrap();
    assert_eq!(channel.recv().await.unwrap(), wire::SUPPORTED);
    for frame in [
        Frame::Start(Scan {
            outbound: MAX_OFFERS,
            inbound: 0,
        }),
        Frame::Pick(0),
        Frame::Since(Cursor::default(), None),
    ] {
        let first = matches!(frame, Frame::Start(_));
        channel.send(&frame.encode().unwrap()).await.unwrap();
        if first {
            assert!(matches!(
                Frame::decode(&channel.recv().await.unwrap()),
                Some(Frame::Offers(_))
            ));
        }
    }
    let Some(Frame::Inventory(page)) = Frame::decode(&channel.recv().await.unwrap()) else {
        panic!("expected inventory")
    };
    (channel, page.all().copied().collect())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupted_transfer_revocation_and_reopen_resume_from_the_durable_page() {
    let Readers {
        root,
        post,
        b,
        c,
        b_proof,
        c_proof,
        server,
        ..
    } = setup().await;
    choose(&b, post, true);
    choose(&c, post, false);
    vote(&b, post, 1, true);
    for i in 2..=9 {
        comment(&b, post, i, None);
    }
    vote(&b, post, 10, false);
    let (mut channel, ids) = begin(&c, &b).await;
    assert_eq!(ids.len(), 5);
    b.nearby_set_sharing_if(false, |f| f()).await.unwrap();
    b.nearby_set_sharing_if(true, |f| f()).await.unwrap();
    let _ = channel.send(&Frame::Need(ids).encode().unwrap()).await;
    assert!(channel.recv().await.is_err());
    // The transport still owns its profile-bound I/O admission after EOF.
    drop(channel);
    let (mut channel, ids) = begin(&c, &b).await;
    channel
        .send(&Frame::Need(ids).encode().unwrap())
        .await
        .unwrap();
    assert!(matches!(
        Frame::decode(&channel.recv().await.unwrap()),
        Some(Frame::Records(_))
    ));
    drop(channel);
    let api = c.discussion_session().unwrap();
    assert!(api.comments(post, None).unwrap().is_empty());
    let turn = api.exchange(&b.user_id(), Scan::default()).await.unwrap();
    assert!(turn.pending);
    assert_eq!(turn.received, 5);
    assert_eq!(likes(&c, post), 0);
    close(c, None).await;
    let (key, account) = identity(30);
    let (restored, _) = participant(&root.path().join("30"), key, account, &c_proof, &b_proof);
    let api = restored.discussion_session().unwrap();
    assert_eq!(api.comments(post, None).unwrap().len(), 3);
    let turn = api.exchange(&b.user_id(), Scan::default()).await.unwrap();
    assert_eq!((turn.received, turn.pending), (4, true));
    let last = api.exchange(&b.user_id(), Scan::default()).await.unwrap();
    assert_eq!((last.received, last.pending), (1, false));
    assert_eq!(api.comments(post, None).unwrap().len(), 8);
    assert_eq!(likes(&restored, post), 0);
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_device_reuses_the_same_position_with_a_different_signed_branch() {
    let Readers {
        root,
        post,
        original,
        b,
        c,
        c_proof,
        server,
        ..
    } = setup().await;
    choose(&b, post, true);
    choose(&c, post, false);
    vote(&b, post, 1, false);
    let api = c.discussion_session().unwrap();
    let grant = api.snapshot(post).unwrap().unwrap().grant;
    let peer = b.user_id();
    assert_eq!(
        api.exchange(&peer, Scan::default()).await.unwrap().received,
        1
    );
    c.roster.lock().unwrap().forget(&b.identity.public());
    close(b, Some(server)).await;

    // Reopen the same writer identity in an older, independent profile
    // with the signed post and grant but no record of its cancellation.
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (key, account) = identity(20);
    let proof = Announce::new_with_account(
        &key,
        &account,
        "fixture",
        socket.local_addr().unwrap().port(),
    );
    let (fork, _) = participant(&root.path().join("fork"), key, account, &proof, &c_proof);
    observe(&c, &proof);
    fork.forum_store
        .cache(
            &original.certificate.device_ed25519_pub,
            &post.author,
            &original,
            None,
        )
        .unwrap();
    fork.forum_store.join_discussion(&grant, || true).unwrap();
    fork.nearby_set_sharing_if(true, |f| f()).await.unwrap();
    choose(&fork, post, true);
    vote(&fork, post, 2, true);
    assert_eq!(likes(&fork, post), 1);
    let server = tokio::spawn(fork.clone().run_inbound_connections_for_test(socket));
    let turn = api.exchange(&peer, Scan::default()).await.unwrap();
    assert_eq!((turn.received, turn.pending), (1, false));
    let view = api.snapshot(post).unwrap().unwrap();
    assert_eq!((view.known_likes, view.unresolved), (0, 0));
    assert_eq!(
        api.exchange(&peer, Scan::default()).await.unwrap().received,
        0
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn policy_and_local_commit_wake_the_native_reader() {
    let Readers {
        root: _root,
        post,
        b,
        c,
        server,
        ..
    } = setup().await;
    choose(&b, post, true);
    choose(&c, post, false);
    vote(&b, post, 1, true);
    c.nearby_set_sharing_if(false, |f| f()).await.unwrap();
    vote(&c, post, 1, true);
    let worker = c.clone();
    let sync = tokio::spawn(async move { worker.run_discussion_sync().await });
    assert_eq!(likes(&b, post), 1);
    c.nearby_set_sharing_if(true, |f| f()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while likes(&b, post) != 2 || likes(&c, post) != 2 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        vote(&c, post, 2, false);
        while likes(&b, post) != 1 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    sync.abort();
    let _ = sync.await;
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn author_rejoins_as_reader_and_withdrawal_retires_a_pending_fetch() {
    let Readers {
        root,
        post,
        b,
        c,
        b_proof,
        server,
        ..
    } = setup().await;
    choose(&c, post, false);
    b.discussion_session()
        .unwrap()
        .set_choices(
            post,
            DiscussionChoices {
                advertise: true,
                participate: true,
                carry: true,
            },
        )
        .unwrap();
    let parent = comment(&c, post, 1, None);
    vote(&c, post, 2, true);
    let peer = b.user_id();
    c.discussion_session()
        .unwrap()
        .exchange(&peer, Scan::default())
        .await
        .unwrap();
    let reply = comment(&b, post, 1, Some(parent));
    let grant = b
        .discussion_session()
        .unwrap()
        .snapshot(post)
        .unwrap()
        .unwrap()
        .grant
        .id();
    let stale = b.discussion_session().unwrap();
    b.set_personal_privacy_guarded(Some(&c.account_id()), true, |f| f())
        .await
        .unwrap();
    assert!(stale.comments(post, None).is_err());
    let filtered = b.discussion_session().unwrap();
    let rows = filtered.comments(post, None).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, reply);
    assert!(rows[0].parent.is_none());
    assert_eq!(likes(&b, post), 0);
    assert!(
        filtered
            .write(
                post,
                [2; 16],
                &DiscussionIntent::Comment {
                    reply_to: Some(parent),
                    text: "blocked".into()
                }
            )
            .is_err()
    );
    b.set_personal_privacy_guarded(Some(&c.account_id()), false, |f| f())
        .await
        .unwrap();
    assert_eq!(likes(&b, post), 1);

    // The author has none of this conversation until joining the exchange
    // under exactly the same participation rules as the other readers.
    let (key, account) = identity(10);
    let proof = Announce::new_with_account(&key, &account, "author", 43421);
    let (author, _) = participant(&root.path().join("10"), key, account, &proof, &b_proof);
    b.roster.lock().unwrap().forget(&proof.public());
    observe(&b, &proof);
    assert_eq!(likes(&author, post), 0);
    choose(&author, post, false);
    let api = author.discussion_session().unwrap();
    let turn = api.exchange(&peer, Scan::default()).await.unwrap();
    assert_eq!(turn.received, 3);
    let rows = api.comments(post, None).unwrap();
    assert_eq!(rows.len(), 2);
    let context = rows
        .iter()
        .find(|row| row.id == reply)
        .unwrap()
        .parent
        .as_ref()
        .unwrap();
    assert_eq!(context.excerpt.as_deref(), Some("message 1"));
    assert_eq!(likes(&author, post), 1);

    let (mut channel, ids) = begin(&c, &b).await;
    assert_eq!(ids, vec![reply]);
    let view = b.discussion_session().unwrap();
    let changed = view.subscribe_views();
    author.nearby_write(Some(post.id), Some(1), None).unwrap();
    let proof = author.forum_store.record(post.id).unwrap().unwrap().0;
    b.forum_store
        .accept_closure(&grant, &proof, || true)
        .unwrap();
    assert!(changed.has_changed().unwrap());
    let _ = channel.send(&Frame::Need(ids).encode().unwrap()).await;
    assert!(channel.recv().await.is_err());
    assert!(view.comment_page(post, None).is_err());
    assert_eq!(
        view.snapshot(post).unwrap().unwrap().state,
        DiscussionState::Closed
    );
    drop(channel);
    close(author, None).await;
    close(c, None).await;
    close(b, Some(server)).await;
}
