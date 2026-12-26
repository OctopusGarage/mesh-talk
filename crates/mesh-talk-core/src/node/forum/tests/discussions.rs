use super::*;
mod exchange;
use crate::node::{
    DiscussionChoices, DiscussionIntent, DiscussionState, OptionalFeature,
    discussion::{Audience, PROBE, Policy, Post, Request, SUPPORTED},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn discussion_discovery_requires_consent_and_stale_requests_cannot_resume() {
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
    let a_server = tokio::spawn(author.clone().run_inbound_connections_for_test(a_socket));
    let b_server = tokio::spawn(reader.clone().run_inbound_connections_for_test(b_socket));
    for node in [&author, &reader] {
        node.nearby_set_sharing_if(true, |f| f()).await.unwrap();
    }
    let session = author.discussion_session().unwrap();
    let post = session
        .publish(
            [18; 16],
            "new",
            &[],
            false,
            Policy {
                audience: Audience::Lan,
                comments: true,
            },
        )
        .unwrap();
    let old = Post {
        id: [19; 16],
        ..post
    };
    author
        .nearby_write(Some(old.id), Some(0), Some("old"))
        .unwrap();
    let read = reader.discussion_session().unwrap();
    assert!(read.join(&a.user_id, post).await.is_err());
    reader.refresh_forum_peer(&a.user_id).await.unwrap();
    reader.fetch_forum_body(&a.user_id, old.id).await.unwrap();
    reader.nearby_bookmark(&a.user_id, post.id).unwrap();
    assert!(read.join(&a.user_id, old).await.is_err());
    assert!(session.offers(&b.user_id, None).await.unwrap().is_empty());
    assert_eq!(
        read.join(&a.user_id, post).await.unwrap(),
        DiscussionState::Active
    );
    let grant = read.snapshot(post).unwrap().unwrap().grant.id();
    assert!(session.offers(&b.user_id, None).await.unwrap().is_empty());
    read.set_choices(
        post,
        DiscussionChoices {
            carry: true,
            advertise: true,
            participate: false,
        },
    )
    .unwrap();
    assert_eq!(session.offers(&b.user_id, None).await.unwrap(), vec![grant]);
    let (link, mut channel) = author.forum_open(&b.user_id, false).await.unwrap();
    link.send(&author, &mut channel, PROBE, false)
        .await
        .unwrap();
    assert_eq!(channel.recv().await.unwrap(), SUPPORTED);
    reader.nearby_set_sharing_if(false, |f| f()).await.unwrap();
    reader.nearby_set_sharing_if(true, |f| f()).await.unwrap();
    let _ = channel
        .send(&Request::Offers { after: None }.encode().unwrap())
        .await;
    assert!(
        tokio::time::timeout(Duration::from_secs(4), channel.recv())
            .await
            .unwrap()
            .is_err()
    );
    let old_session = reader.discussion_session().unwrap();
    reader.set_optional_feature(OptionalFeature::Forum, false);
    reader.set_optional_feature(OptionalFeature::Forum, true);
    assert!(old_session.snapshot(post).is_err());
    let before_change = reader.discussion_session().unwrap();
    let lan = reader.physical_lan_only();
    reader.set_physical_lan_only(!lan).await;
    reader.set_physical_lan_only(lan).await;
    assert!(before_change.snapshot(post).is_err());
    reader.nearby_clear_cache().unwrap();
    author.nearby_set_sharing_if(false, |f| f()).await.unwrap();
    a_server.abort();
    let _ = a_server.await;
    reader
        .discussion_session()
        .unwrap()
        .set_choices(
            post,
            DiscussionChoices {
                participate: true,
                ..Default::default()
            },
        )
        .unwrap();
    let offline = reader.discussion_session().unwrap();
    offline
        .write(
            post,
            [9; 16],
            &DiscussionIntent::Vote {
                liked: true,
                reviewed: vec![],
            },
        )
        .unwrap();
    assert_eq!(offline.snapshot(post).unwrap().unwrap().known_likes, 1);
    b_server.abort();
    let _ = b_server.await;
}
