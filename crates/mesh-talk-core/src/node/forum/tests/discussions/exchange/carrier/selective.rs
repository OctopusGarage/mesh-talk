//! Two independent sources. The last readers have no route to either author.
use super::*;
mod capacity;
mod physical;
use crate::node::{
    Retention,
    discussion::selective::{
        SelectiveGrant,
        relay::{self as v5, Frame as Message, Kind},
    },
};

struct Site {
    node: Arc<Node>,
    proof: Announce,
    server: tokio::task::JoinHandle<()>,
}
impl Site {
    async fn start(root: &Path, seed: u8, sharing: bool) -> Self {
        let (socket, proof) = endpoint(seed).await;
        let (_, other) = endpoint(91).await;
        let node = open_participant(root, seed, &proof, &other);
        node.roster.lock().unwrap().forget(&other.public());
        if sharing {
            node.nearby_set_sharing_if(true, |f| f()).await.unwrap();
        }
        let server = tokio::spawn(node.clone().run_inbound_connections_for_test(socket));
        Self {
            node,
            proof,
            server,
        }
    }

    fn connect(&self, to: &Self) {
        for (n, p) in [(self, &to.proof), (to, &self.proof)] {
            n.node.roster.lock().unwrap().forget(&p.public());
            observe(&n.node, p);
        }
    }

    async fn stop(self) {
        close(self.node, Some(self.server)).await
    }

    fn api(&self) -> crate::node::DiscussionSession<'_> {
        self.node.discussion_session().unwrap()
    }

    async fn join(&self, source: &Self, post: Post, author: &str) -> SelectiveGrant {
        self.connect(source);
        let peer = source.node.user_id();
        self.node.refresh_forum_peer(&peer).await.unwrap();
        assert_eq!(
            self.node
                .nearby_read_author(author, post.id)
                .await
                .unwrap()
                .body,
            "portable post"
        );
        assert_eq!(
            self.api().join_selective_from(&peer, post).await.unwrap(),
            DiscussionState::Active
        );
        self.api().selective_snapshot(post).unwrap().unwrap().grant
    }

    fn select(&self, g: &SelectiveGrant, id: Id) {
        let api = self.api();
        let item = api.selective_item(g, id).unwrap();
        api.retain_selective(g, &item, Retention::Relay).unwrap();
    }

    async fn pull(&self, source: &Self, post: Post) -> DiscussionTurn {
        self.connect(source);
        let turn = self
            .api()
            .pull_selective(&source.node.user_id(), post, 0)
            .await
            .unwrap();
        assert!(turn.bytes <= wire::TURN_BYTES);
        turn
    }

    fn write(&self, g: &SelectiveGrant, tag: u8, parent: Option<Id>) -> Id {
        self.api()
            .write_selective(
                g,
                [tag; 16],
                &DiscussionIntent::Comment {
                    text: format!("message {tag}"),
                    reply_to: parent,
                },
            )
            .unwrap()
    }
}

async fn send(channel: &mut Channel, frame: Message) {
    channel.send(&frame.encode().unwrap()).await.unwrap();
}
async fn recv(channel: &mut Channel) -> Message {
    Message::decode(&channel.recv().await.unwrap()).unwrap()
}

// Observe exactly what an untrusted matcher can name. Never infer
// non-disclosure solely from the honest reader's final projection.
async fn live_offer(reader: &Site, source: &Site, g: &SelectiveGrant) -> (Channel, Vec<Id>) {
    offered_page(reader, source, g, false).await
}

async fn offered_page(
    reader: &Site,
    source: &Site,
    g: &SelectiveGrant,
    batch: bool,
) -> (Channel, Vec<Id>) {
    let (probe, supported) = if batch {
        (v5::BATCH_PROBE, v5::BATCH_SUPPORTED)
    } else {
        (v5::PROBE, v5::SUPPORTED)
    };
    reader.connect(source);
    let (link, mut channel) = reader
        .node
        .forum_open(&source.node.user_id(), false)
        .await
        .unwrap();
    link.send(&reader.node, &mut channel, probe, false)
        .await
        .unwrap();
    assert_eq!(channel.recv().await.unwrap(), supported);
    send(
        &mut channel,
        Message::Start {
            scan: Scan {
                outbound: MAX_OFFERS,
                inbound: 0,
            },
            read_only: true,
            sweep: [5; 16],
        },
    )
    .await;
    let Message::Offers(page) = recv(&mut channel).await else {
        panic!("expected offers")
    };
    assert_eq!(page.ids, vec![g.id()]);
    send(&mut channel, Message::Pick(0)).await;
    assert_eq!(recv(&mut channel).await, Message::Open);
    send(&mut channel, Message::Open).await;
    for _ in 0..3 {
        let Message::Page(page) = recv(&mut channel).await else {
            panic!("expected inventory")
        };
        if page.kind == Kind::Live {
            return (channel, page.ids);
        }
        assert!(page.ids.is_empty());
        send(&mut channel, Message::Need(vec![])).await;
        assert_eq!(recv(&mut channel).await, Message::Items(vec![]));
        send(&mut channel, Message::Stored).await;
    }
    panic!("no live page");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selective_desktop_pair_requires_current_board_and_separate_advertising() {
    use crate::node::{PostSelection, RelayChange};
    let dir = tempfile::tempdir().unwrap();
    let alice = Site::start(dir.path(), 12, true).await;
    let carrier = Site::start(dir.path(), 22, true).await;
    let reader = Site::start(dir.path(), 32, false).await;
    let (_host, active) = tokio::sync::watch::channel(());
    carrier.node.set_discussion_authorization(Some(active));
    let author = alice.node.account_id();
    let device = alice.node.user_id();
    let post = alice
        .api()
        .publish_selective([2; 16], "portable post", &[], false, Audience::Lan)
        .unwrap();
    alice
        .node
        .nearby_choose_carry(&device, post.id, 1, true)
        .unwrap();
    let g = carrier.join(&alice, post, &author).await;
    alice.api().set_selective_choices(&g, true, true).unwrap();
    let id = alice.write(&g, 4, None);
    assert_eq!(carrier.pull(&alice, post).await.received, 1);
    alice.stop().await;

    let mut ticket = [0; 16];
    let row = carrier.node.nearby_posts().unwrap().pop().unwrap();
    hex::decode_to_slice(row.carry_ticket.unwrap(), &mut ticket).unwrap();
    let choice = PostSelection {
        device,
        ticket,
        revision: 1,
    };
    let api = carrier.api().for_board(|| true);
    assert_eq!(api.review_post_bytes(post, &choice).unwrap(), 13);
    let change = RelayChange {
        target: id,
        generation: api.relay_generation(),
        intent: [9; 16],
        expected: Retention::Cached,
        desired: Retention::Relay,
        also_post: Some(choice),
    };
    let retired = carrier.api().for_board(|| false);
    assert!(retired.apply_relay_change(post, g.id(), &change).is_err());
    assert!(api.relay_entries(false, None).unwrap().0.is_empty());
    api.apply_relay_change(post, g.id(), &change).unwrap();
    let choices = api.selective_snapshot(post).unwrap().unwrap();
    assert!(!choices.advertise && !choices.participate);
    assert_eq!(reader.join(&carrier, post, &author).await, g);
    assert_eq!(reader.pull(&carrier, post).await.matched, 0);
    api.set_reviewed_choices(&g, false, true, api.relay_generation())
        .unwrap();
    assert_eq!(reader.pull(&carrier, post).await.received, 1);
    carrier.node.forum_store.clear_reader_cache().unwrap();
    let api = carrier.api();
    let (entries, more) = api.relay_entries(false, None).unwrap();
    assert!(!more && entries.len() == 1 && entries[0].target == Some(id));
    api.retire_choice(g.id(), Some(id), api.relay_generation(), false)
        .unwrap();
    assert_eq!(
        api.selective_item(&g, id).unwrap().retention,
        Retention::Saved
    );
    assert!(!api.relay_enabled_for(g.id()).unwrap());
    assert!(carrier.node.nearby_posts().unwrap().is_empty());
    reader.stop().await;
    carrier.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selective_two_sources_restart_stop_and_proof_only_relay() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let alice = Site::start(root, 10, true).await;
    let author = alice.node.account_id();
    let post = alice
        .api()
        .publish_selective([10; 16], "portable post", &[], false, Audience::Lan)
        .unwrap();
    alice
        .node
        .nearby_choose_carry(&alice.node.user_id(), post.id, 1, true)
        .unwrap();
    let mei = Site::start(root, 20, true).await;
    let g = mei.join(&alice, post, &author).await;
    choose_reviewed_copy(&mei.node, &alice.node.user_id(), post.id, 1, true);
    let bob = Site::start(root, 30, true).await;
    let actor = bob.node.account_id();
    let chen = Site::start(root, 40, true).await;
    let stale = Site::start(root, 50, true).await;
    for site in [&bob, &chen, &stale] {
        assert_eq!(site.join(&alice, post, &author).await, g);
    }
    alice.stop().await;
    mei.stop().await;
    bob.api().set_selective_choices(&g, true, true).unwrap();
    let parent = bob.write(&g, 1, None);
    let reply = bob.write(&g, 2, Some(parent));
    let sibling = bob.write(&g, 3, Some(parent));
    for site in [&chen, &stale] {
        assert_eq!(site.pull(&bob, post).await.received, 3);
        site.select(&g, reply);
        assert!(
            !site
                .api()
                .selective_snapshot(post)
                .unwrap()
                .unwrap()
                .advertise
        );
        site.api().set_selective_choices(&g, false, true).unwrap();
    }
    stale.stop().await;
    chen.stop().await;
    bob.stop().await;

    let mei = Site::start(root, 20, false).await;
    let chen = Site::start(root, 40, false).await;
    let dana = Site::start(root, 60, false).await;
    dana.connect(&chen);
    assert!(
        dana.api()
            .join_selective_from(&chen.node.user_id(), post)
            .await
            .is_err()
    );
    assert!(
        dana.api()
            .pull_selective(&chen.node.user_id(), post, 0)
            .await
            .is_err()
    );
    assert_eq!(dana.join(&mei, post, &author).await, g);
    assert!(
        dana.api()
            .join_selective_from(&chen.node.user_id(), post)
            .await
            .is_err()
    );
    assert_eq!(dana.pull(&mei, post).await.matched, 0);
    chen.node
        .set_personal_privacy_guarded(Some(&actor), true, |f| f())
        .await
        .unwrap();
    let (blocked, ids) = live_offer(&dana, &chen, &g).await;
    assert!(ids.is_empty());
    drop(blocked);
    chen.node
        .set_personal_privacy_guarded(Some(&actor), false, |f| f())
        .await
        .unwrap();
    let (mut channel, ids) = live_offer(&dana, &chen, &g).await;
    assert_eq!(ids, vec![reply]);
    send(&mut channel, Message::Need(vec![1])).await;
    assert!(channel.recv().await.is_err());
    drop(channel);
    let (mut pending, ids) = live_offer(&dana, &chen, &g).await;
    assert_eq!(ids, vec![reply]);
    chen.api().stop_selective(g.id(), reply, false).unwrap();
    send(&mut pending, Message::Need(vec![0])).await;
    assert!(pending.recv().await.is_err());
    drop(pending);
    assert_eq!(
        chen.api().selective_item(&g, reply).unwrap().retention,
        Retention::Saved
    );
    assert_eq!(dana.pull(&chen, post).await.received, 0);
    chen.select(&g, reply);
    assert_eq!(dana.pull(&chen, post).await.received, 1);
    assert_eq!(dana.pull(&chen, post).await.received, 0);
    let page = dana.api().selective_comment_page(&g, None).unwrap();
    assert_eq!(page.comments.len(), 1);
    assert_eq!(page.comments[0].reply_to, Some(parent));
    assert!(page.comments[0].parent.is_none());
    assert!(dana.api().selective_item(&g, sibling).is_err());
    assert!(dana.api().selective_exports(&g).unwrap().is_empty());
    assert!(!dana.node.nearby_sharing().unwrap());

    let other = Site::start(root, 70, false).await;
    other.join(&mei, post, &author).await;
    mei.stop().await;
    assert_eq!(other.pull(&chen, post).await.received, 1);
    other.stop().await;

    let bob = Site::start(root, 30, false).await;
    bob.api()
        .write_selective(&g, [4; 16], &DiscussionIntent::Delete { target: reply })
        .unwrap();
    assert_eq!(chen.pull(&bob, post).await.received, 1);
    bob.stop().await;
    assert_eq!(dana.pull(&chen, post).await.received, 1);
    chen.stop().await;
    let stale = Site::start(root, 50, false).await;
    assert_eq!(dana.pull(&stale, post).await.received, 0);
    assert!(
        dana.api()
            .selective_item(&g, reply)
            .unwrap()
            .evidence
            .deletion()
            .is_some()
    );
    stale.stop().await;
    dana.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selective_turns_resume_after_four_and_reverse_a_signed_closure() {
    let dir = tempfile::tempdir().unwrap();
    let alice = Site::start(dir.path(), 11, true).await;
    let bob = Site::start(dir.path(), 21, true).await;
    let post = alice
        .api()
        .publish_selective([1; 16], "portable post", &[], false, Audience::Lan)
        .unwrap();
    alice
        .node
        .nearby_choose_carry(&alice.node.user_id(), post.id, 1, true)
        .unwrap();
    let g = bob.join(&alice, post, &alice.node.account_id()).await;
    alice.api().set_selective_choices(&g, true, false).unwrap();
    bob.api().set_selective_choices(&g, true, true).unwrap();
    let from_alice = alice.write(&g, 10, None);
    for tag in 1..=9 {
        bob.write(&g, tag, None);
    }
    let peer = bob.node.user_id();
    for (i, (received, pending)) in [(4, true), (4, true), (1, false), (0, false)]
        .into_iter()
        .enumerate()
    {
        let turn = alice
            .api()
            .exchange_selective(&peer, Scan::default())
            .await
            .unwrap();
        assert_eq!(
            (turn.matched, turn.received, turn.pending),
            (1, received, pending)
        );
        assert!(turn.bytes <= wire::TURN_BYTES);
        if i == 0 {
            // Five remain. A dropped offer must leave all five available,
            // even after the supplier narrows the next comparison to four.
            let (channel, ids) = live_offer(&alice, &bob, &g).await;
            assert_eq!(ids.len(), 4);
            drop(channel);
        }
    }
    assert_eq!(
        bob.api().selective_item(&g, from_alice).unwrap().retention,
        Retention::Cached
    );
    assert_eq!(
        alice
            .api()
            .selective_comment_page(&g, None)
            .unwrap()
            .comments
            .len(),
        10
    );
    // Only Bob advertises. Alice must still be able to answer with closure.
    alice
        .node
        .nearby_write(Some(post.id), Some(1), None)
        .unwrap();
    let closed = alice
        .api()
        .exchange_selective(&peer, Scan::default())
        .await
        .unwrap();
    assert_eq!(closed.received, 0);
    assert_eq!(
        bob.api().selective_snapshot(post).unwrap().unwrap().state,
        DiscussionState::Closed
    );
    assert!(bob.api().selective_comment_page(&g, None).is_err());
    alice.stop().await;
    bob.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selective_queue_rotates_matches_and_finishes_without_restarting_completed_pages() {
    let dir = tempfile::tempdir().unwrap();
    let source = Site::start(dir.path(), 10, true).await;
    let reader = Site::start(dir.path(), 20, true).await;
    let mut grants = Vec::new();
    for tag in [1, 2] {
        let post = source
            .api()
            .publish_selective([tag; 16], "portable post", &[], false, Audience::Lan)
            .unwrap();
        source
            .node
            .nearby_choose_carry(&source.node.user_id(), post.id, 1, true)
            .unwrap();
        let g = reader.join(&source, post, &source.node.account_id()).await;
        assert!(reader.api().refresh_selective(&g).is_err());
        reader.api().set_selective_choices(&g, true, false).unwrap();
        source.api().set_selective_choices(&g, true, true).unwrap();
        grants.push(g);
    }
    grants.sort_by_key(|g| g.id());
    for tag in 1..=9 {
        source.write(&grants[0], tag, None);
    }
    source.write(&grants[1], 10, None);
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let n = &reader.node;
    n.forum_catalog.discussion_turns.set(tx).unwrap();
    // Startup reconstructs eligibility even without the setup notifications.
    for wake in [
        &n.forum_catalog.discussion_changed,
        &n.forum_store.selective_work,
    ] {
        tokio::select! {
            biased;
            _ = wake.notified()=>{},
            _ = std::future::ready(())=>{},
        }
    }
    let worker = n.clone();
    let sync = tokio::spawn(async move { worker.run_discussion_sync().await });
    let mut sizes = Vec::new();
    for (i, rows) in [4, 1, 4, 0, 1, 0].into_iter().enumerate() {
        let (turn, empty) = tokio::time::timeout(std::time::Duration::from_secs(20), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let turn = turn.unwrap();
        assert_eq!((turn.matched, turn.received, empty), (1, rows, i == 5));
        sizes.push(turn.bytes);
    }
    // The two visits after the quiet grant completes omit its pages.
    assert!(sizes[3] < sizes[1]);
    assert_eq!(sizes[3], sizes[5]);
    source.write(&grants[1], 11, None);
    reader.api().refresh_selective(&grants[1]).unwrap();
    for rows in [0, 1] {
        let (turn, empty) = tokio::time::timeout(std::time::Duration::from_secs(20), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((turn.unwrap().received, empty), (rows, rows == 1));
    }
    let writes = || n.storage.database().successful_write_commits();
    let before = writes();
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(3200), rx.recv())
            .await
            .is_err()
    );
    assert!(!sync.is_finished());
    assert_eq!(writes(), before);
    println!("forum_r5 phase=idle observed_ms=3200 extra_turns=0 receiver_writes=0 quiet_turn=2");
    sync.abort();
    let _ = sync.await;
    reader.stop().await;
    source.stop().await;
}
