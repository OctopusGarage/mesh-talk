use super::*;
use crate::node::DiscussionTurn;

async fn endpoint(seed: u8) -> (TcpListener, Announce) {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (key, account) = identity(seed);
    let proof = Announce::new_with_account(
        &key,
        &account,
        "participant",
        socket.local_addr().unwrap().port(),
    );
    (socket, proof)
}

fn open_participant(root: &Path, seed: u8, own: &Announce, peer: &Announce) -> Arc<Node> {
    let (key, account) = identity(seed);
    participant(&root.join(seed.to_string()), key, account, own, peer).0
}

struct Visit {
    node: Arc<Node>,
    proof: Announce,
    server: tokio::task::JoinHandle<()>,
}

impl Visit {
    async fn start(root: &Path, reader: &Announce) -> Self {
        let (socket, proof) = endpoint(20).await;
        let node = open_participant(root, 20, &proof, reader);
        assert!(node.nearby_sharing().unwrap());
        let server = tokio::spawn(node.clone().run_inbound_connections_for_test(socket));
        Self {
            node,
            proof,
            server,
        }
    }

    fn connect(&self, reader: &Node) {
        reader.roster.lock().unwrap().forget(&self.proof.public());
        observe(reader, &self.proof);
    }

    async fn join(&self, reader: &Arc<Node>, post: Post, author: &str) {
        self.connect(reader);
        reader.nearby_set_sharing_if(true, |f| f()).await.unwrap();
        let peer = self.node.user_id();
        let api = reader.discussion_session().unwrap();
        assert!(api.join(&peer, post).await.is_err());
        reader.refresh_forum_peer(&peer).await.unwrap();
        assert_eq!(
            reader
                .nearby_read_author(author, post.id)
                .await
                .unwrap()
                .body,
            "portable post"
        );
        assert_eq!(
            api.join(&peer, post).await.unwrap(),
            DiscussionState::Active
        );
        choose(reader, post, false);
    }

    async fn sync(&self, reader: &Arc<Node>) -> DiscussionTurn {
        let turn = reader
            .discussion_session()
            .unwrap()
            .exchange(&self.node.user_id(), Scan::default())
            .await
            .unwrap();
        assert!(turn.bytes <= wire::TURN_BYTES);
        turn
    }
    async fn stop(self) {
        close(self.node, Some(self.server)).await;
    }
}

fn carry(node: &Arc<Node>, post: Post, enabled: bool) {
    node.discussion_session()
        .unwrap()
        .set_choices(
            post,
            DiscussionChoices {
                participate: false,
                advertise: enabled,
                carry: enabled,
            },
        )
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_author_isolated_visits_reopen_return_and_signed_closure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (socket, a) = endpoint(10).await;
    let (_, b) = endpoint(20).await;
    let author = open_participant(root, 10, &a, &b);
    let author_id = author.account_id();
    let carrier = open_participant(root, 20, &b, &a);
    for n in [&author, &carrier] {
        n.nearby_set_sharing_if(true, |f| f()).await.unwrap();
    }
    let server = tokio::spawn(author.clone().run_inbound_connections_for_test(socket));
    let post = author
        .discussion_session()
        .unwrap()
        .publish(
            [12; 16],
            "portable post",
            &[],
            false,
            Policy {
                audience: Audience::Lan,
                comments: true,
            },
        )
        .unwrap();
    author
        .nearby_choose_carry(&a.user_id, post.id, 1, true)
        .unwrap();
    carrier.refresh_forum_peer(&a.user_id).await.unwrap();
    carrier
        .nearby_read_author(&author_id, post.id)
        .await
        .unwrap();
    carrier.nearby_bookmark(&a.user_id, post.id).unwrap();
    carrier
        .nearby_choose_carry(&a.user_id, post.id, 1, true)
        .unwrap();
    carrier
        .discussion_session()
        .unwrap()
        .join(&a.user_id, post)
        .await
        .unwrap();
    carry(&carrier, post, true);
    close(carrier, None).await;

    // Hold a signed but undelivered withdrawal. No author device or signing
    // key participates in any of the reader encounters below.
    author.nearby_write(Some(post.id), Some(1), None).unwrap();
    let withdrawal = author.forum_store.record(post.id).unwrap().unwrap().0;
    close(author, Some(server)).await;

    // Each simulated LAN has a distinct one-peer roster. Only the carrier
    // listens. Reopen the same encrypted profile on a fresh socket each time.
    let (_, c) = endpoint(30).await;
    let visit = Visit::start(root, &c).await;
    let carol = open_participant(root, 30, &c, &visit.proof);
    visit.join(&carol, post, &author_id).await;
    vote(&carol, post, 1, true);
    let original = comment(&carol, post, 2, None);
    assert_eq!(visit.sync(&carol).await.received, 0);
    assert_eq!(likes(&visit.node, post), 1);
    visit.stop().await;

    let (_, d) = endpoint(40).await;
    let visit = Visit::start(root, &d).await;
    let david = open_participant(root, 40, &d, &visit.proof);
    // Original copying remains independently enabled.
    carry(&visit.node, post, false);
    visit.join(&david, post, &author_id).await;
    assert_eq!(visit.sync(&david).await.matched, 0);
    assert_eq!(likes(&david, post), 0);
    carry(&visit.node, post, true);
    for (node, peer) in [(&david, &visit.proof), (&visit.node, &d)] {
        node.nearby_set_sharing_scope_if(ForumSharingScope::AllEligible, |f| f())
            .await
            .unwrap();
        let mut roster = node.roster.lock().unwrap();
        roster.forget(&peer.public());
        roster.update_routed(peer, Ipv4Addr::LOCALHOST.into(), &node.user_id());
    }
    // Sharing permits routing on both nodes. This particular grant does not.
    assert_eq!(visit.sync(&david).await.matched, 0);
    visit.connect(&david);
    visit.node.roster.lock().unwrap().forget(&d.public());
    observe(&visit.node, &d);
    for node in [&visit.node, &david] {
        node.set_personal_privacy_guarded(Some(&carol.account_id()), true, |f| f())
            .await
            .unwrap();
        assert_eq!(visit.sync(&david).await.received, 0);
        assert_eq!(likes(&david, post), 0);
        node.set_personal_privacy_guarded(Some(&carol.account_id()), false, |f| f())
            .await
            .unwrap();
    }
    assert_eq!(visit.sync(&david).await.received, 2);
    assert_eq!(likes(&david, post), 1);
    let replay = visit.sync(&david).await;
    assert_eq!((replay.received, replay.pending), (0, false));
    let reply = comment(&david, post, 1, Some(original));
    vote(&david, post, 2, true);
    visit.sync(&david).await;
    assert_eq!(likes(&carol, post), 1);
    assert_eq!(likes(&visit.node, post), 2);
    visit.stop().await;

    let visit = Visit::start(root, &c).await;
    visit.connect(&carol);
    assert_eq!(visit.sync(&carol).await.received, 2);
    assert_eq!(likes(&carol, post), 2);
    let api = carol.discussion_session().unwrap();
    assert!(
        api.comments(post, None)
            .unwrap()
            .iter()
            .any(|r| r.id == reply
                && r.reply_to == Some(original)
                && r.actor == david.account.public().ed25519_pub)
    );
    vote(&carol, post, 3, false);
    api.write(
        post,
        [4; 16],
        &DiscussionIntent::Delete { target: original },
    )
    .unwrap();
    visit.sync(&carol).await;
    visit.stop().await;

    let visit = Visit::start(root, &d).await;
    visit.connect(&david);
    assert_eq!(visit.sync(&david).await.received, 2);
    assert_eq!(likes(&david, post), 1);
    let comments = david
        .discussion_session()
        .unwrap()
        .comments(post, None)
        .unwrap();
    assert!(
        comments
            .iter()
            .any(|r| r.id == original && r.deleted && r.text.is_none())
    );
    assert!(comments.iter().any(|r| r.id == reply && !r.deleted));
    visit.stop().await;

    // Inject the delayed proof only at Carol. Both subsequent transfers
    // require an exact match and independent consent to carry controls.
    let grant = api.snapshot(post).unwrap().unwrap().grant.id();
    carry(&carol, post, true);
    carol
        .forum_store
        .accept_closure(&grant, &withdrawal, || true)
        .unwrap();
    let visit = Visit::start(root, &c).await;
    visit.connect(&carol);
    visit.sync(&carol).await;
    assert_eq!(
        visit
            .node
            .discussion_session()
            .unwrap()
            .snapshot(post)
            .unwrap()
            .unwrap()
            .state,
        DiscussionState::Closed
    );
    visit.stop().await;
    let visit = Visit::start(root, &d).await;
    visit.connect(&david);
    choose(&david, post, true);
    visit.sync(&david).await;
    let api = david.discussion_session().unwrap();
    assert_eq!(
        api.snapshot(post).unwrap().unwrap().state,
        DiscussionState::Closed
    );
    assert!(api.comments(post, None).is_err());
    visit.stop().await;
    close(carol, None).await;
    close(david, None).await;
}
