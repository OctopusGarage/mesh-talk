//! One origin, one persistent carrier and a fresh reader. The controller
//! must wait for the author process to exit before allowing the second leg.
use super::capacity::scan_peer;
use super::*;
use crate::node::forum::tests::physical::{Host, Presence, connect, line, signal};
use std::collections::BTreeMap;

const BODY: &str = "physical selective post";

impl Host {
    fn api(&self) -> crate::node::DiscussionSession<'_> {
        self.node.discussion_session().unwrap()
    }

    async fn read_post(&self, carried: bool) -> SelectiveGrant {
        let peer = &self.other.user_id;
        self.node.refresh_forum_peer(peer).await.unwrap();
        let rows = self.node.nearby_posts().unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert!(row.carrier.as_ref() == Some(peer));
        assert_eq!(row.device == *peer, !carried);
        let post = Post {
            author: hex::decode(&row.author_key).unwrap().try_into().unwrap(),
            id: hex::decode(&row.id).unwrap().try_into().unwrap(),
        };
        assert_eq!(
            self.node
                .nearby_read_author(&row.author, post.id)
                .await
                .unwrap()
                .body,
            BODY
        );
        assert_eq!(
            self.api().join_selective_from(peer, post).await.unwrap(),
            DiscussionState::Active
        );
        self.api().selective_snapshot(post).unwrap().unwrap().grant
    }

    async fn pull(&self, post: Post, phase: &str, expected: usize) {
        scan_peer(&self.node, &self.other.user_id, post, phase, expected).await;
        scan_peer(&self.node, &self.other.user_id, post, "unchanged", 0).await;
    }

    fn comments(&self, grant: &SelectiveGrant) -> BTreeMap<String, Id> {
        let mut after = None;
        let mut seen = BTreeMap::new();
        loop {
            let page = self.api().selective_comment_page(grant, after).unwrap();
            for c in page.comments {
                if c.actor != grant.post.author {
                    assert_eq!(c.text.as_deref(), Some("offline reply"));
                    assert!(c.reply_to.is_some() && c.parent.is_none());
                } else {
                    assert!(c.reply_to.is_none());
                }
                assert!(seen.insert(c.text.unwrap(), c.id).is_none());
            }
            let Some(next) = page.next else { return seen };
            assert!(Some(next) > after);
            after = Some(next);
        }
    }

    fn comment(&self, grant: &SelectiveGrant, tag: u128, reply_to: Option<Id>) {
        let text = if reply_to.is_some() {
            "offline reply".to_owned()
        } else {
            format!("comment {tag:03}")
        };
        self.api()
            .write_selective(
                grant,
                tag.to_le_bytes(),
                &DiscussionIntent::Comment { text, reply_to },
            )
            .unwrap();
    }

    async fn shutdown(self) {
        close(self.node, Some(self.server)).await;
    }
}

async fn author(host: &Host, published: usize) {
    host.node
        .nearby_set_sharing_if(true, |f| f())
        .await
        .unwrap();
    let post = host
        .api()
        .publish_selective([1; 16], BODY, &[], false, Audience::Lan)
        .unwrap();
    host.node
        .nearby_choose_carry(&host.node.user_id(), post.id, 1, true)
        .unwrap();
    let g = host.api().selective_snapshot(post).unwrap().unwrap().grant;
    host.api().set_selective_choices(&g, true, true).unwrap();
    for i in 1..=published as u128 {
        host.comment(&g, i, None);
    }
    signal("published");
    assert_eq!(line(), "stored");
}

async fn select(host: &Host, published: usize, selected: usize) -> (SelectiveGrant, Id, Id) {
    assert_eq!(line(), "published");
    host.node
        .nearby_set_sharing_if(true, |f| f())
        .await
        .unwrap();
    let g = host.read_post(false).await;
    host.pull(g.post, "cold", published).await;
    choose_reviewed_copy(&host.node, &host.other.user_id, g.post.id, 1, true);
    let comments = host.comments(&g);
    assert_eq!(comments.len(), published);
    let id = |tag: usize| comments[&format!("comment {tag:03}")];
    for i in 1..=selected + 1 {
        let item = host.api().selective_item(&g, id(i)).unwrap();
        let choice = if i > selected {
            Retention::Saved
        } else {
            Retention::Relay
        };
        host.api().retain_selective(&g, &item, choice).unwrap();
    }
    host.api().set_selective_choices(&g, true, true).unwrap();
    (g, id(1), id(selected + 1))
}

fn serve(host: &Host, g: &SelectiveGrant, first: Id, private: Id) {
    assert!(host.node.nearby_sharing().unwrap());
    assert_eq!(
        host.api().selective_item(g, first).unwrap().retention,
        Retention::Relay
    );
    assert_eq!(
        host.api().selective_item(g, private).unwrap().retention,
        Retention::Saved
    );
    // The original author is gone. Referencing a private parent must not
    // implicitly authorize serving that parent to the next reader.
    host.comment(g, 1, Some(private));
    signal("reopened");
    assert_eq!(line(), "stop");
    let api = host.api();
    api.retire_choice(g.id(), Some(first), api.relay_generation(), false)
        .unwrap();
    assert_eq!(
        api.selective_item(g, first).unwrap().retention,
        Retention::Saved
    );
    signal("stopped");
    assert_eq!(line(), "finish");
}

async fn reader(host: &Host, selected: usize) {
    assert_eq!(line(), "reopened");
    let g = host.read_post(true).await;
    for stopped in [false, true] {
        if stopped {
            signal("stop");
            assert_eq!(line(), "stopped");
            let mut cached = selected + 1;
            while cached > 0 {
                let cleared = host.api().trim_selective_cache().unwrap();
                assert!((1..=cached).contains(&cleared));
                cached -= cleared;
            }
            assert!(host.comments(&g).is_empty());
            host.pull(g.post, "after_stop", selected).await;
        } else {
            host.pull(g.post, "offline_author", selected + 1).await;
        }
        let mut comments = host.comments(&g);
        assert!(comments.remove("offline reply").is_some());
        let start = if stopped { 2 } else { 1 };
        assert!(
            comments
                .into_keys()
                .eq((start..=selected).map(|i| format!("comment {i:03}")))
        );
        assert!(host.api().selective_exports(&g).unwrap().is_empty());
    }
    signal("finish");
}

async fn run(published: usize, selected: usize) {
    let temp = tempfile::tempdir().unwrap();
    let device = DeviceIdentity::generate();
    let account = Account::generate();
    let open = |peer| {
        let (signing, exchange) = device.secret_bytes();
        connect(
            temp.path(),
            DeviceIdentity::from_secret_bytes(signing, exchange),
            Account::from_secret_bytes_with_created_at(
                account.secret_bytes(),
                account.created_at_ms(),
            )
            .unwrap(),
            peer,
            Presence::Unicast,
        )
    };
    let mut host = open("MESH_FORUM_TEST_PEER").await;
    assert!(host.physical);
    match std::env::var("MESH_FORUM_TEST_ROLE").unwrap().as_str() {
        "author" => author(&host, published).await,
        "carrier" => {
            let (g, first, private) = select(&host, published, selected).await;
            host.shutdown().await;
            signal("stored");
            assert_eq!(line(), "restart");
            host = open("MESH_FORUM_TEST_NEXT").await;
            assert!(host.physical);
            serve(&host, &g, first, private);
        }
        "reader" => reader(&host, selected).await,
        _ => panic!("expected author, carrier or reader"),
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires physical LAN hosts and a trusted, sequenced announcement exchange"]
async fn physical_selective_relay() {
    run(9, 4).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires physical LAN hosts and a trusted, sequenced announcement exchange"]
async fn physical_selective_capacity() {
    run(260, 192).await;
}
