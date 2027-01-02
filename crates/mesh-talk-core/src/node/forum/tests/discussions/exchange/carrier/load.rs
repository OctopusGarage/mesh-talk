//! Measure the native queue with one peer and two grants ordered by ID.
use super::*;
use std::time::Instant;
type Turns = tokio::sync::mpsc::Receiver<crate::node::forum_catalog::ObservedDiscussionTurn>;

async fn drain(turns: &mut Turns, phase: &str, start: Instant) -> (Vec<usize>, usize) {
    let mut rows = Vec::new();
    let mut bytes = 0;
    for _ in 0..=32 {
        let (turn, empty) = tokio::time::timeout(Duration::from_secs(20), turns.recv())
            .await
            .expect("missing exchange turn")
            .unwrap();
        let turn = turn.expect("exchange failed");
        assert!(turn.bytes <= wire::TURN_BYTES);
        assert_eq!(turn.matched, 1);
        bytes += turn.bytes;
        rows.push(turn.received);
        if empty {
            println!(
                "forum_p5 phase={phase} turns={} rows={} bytes={bytes} duration_us={}",
                rows.len(),
                rows.iter().sum::<usize>(),
                start.elapsed().as_micros()
            );
            return (rows, bytes);
        }
    }
    panic!("discussion queue did not settle");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quiet_discussion_progresses_before_busy_catch_up_and_queue_returns_to_idle() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, a) = endpoint(10).await;
    let (_unused, b) = endpoint(20).await;
    let publisher = open_participant(dir.path(), 10, &a, &b);
    let reader = open_participant(dir.path(), 20, &b, &a);
    for node in [&publisher, &reader] {
        node.nearby_set_sharing_if(true, |f| f()).await.unwrap();
    }
    let server = tokio::spawn(publisher.clone().run_inbound_connections_for_test(listener));
    let publish = |seed| {
        let api = publisher.discussion_session().unwrap();
        let post = api
            .publish(
                [seed; 16],
                "queue",
                &[],
                false,
                Policy {
                    audience: Audience::Lan,
                    comments: true,
                },
            )
            .unwrap();
        api.snapshot(post).unwrap().unwrap().grant
    };
    let mut grants = [publish(1), publish(2)];
    grants.sort_by_key(|grant| grant.id());
    let [busy, quiet] = grants;
    reader.refresh_forum_peer(&a.user_id).await.unwrap();
    for grant in [&busy, &quiet] {
        reader
            .discussion_session()
            .unwrap()
            .join(&a.user_id, grant.post)
            .await
            .unwrap();
        choose(&publisher, grant.post, true);
        choose(&reader, grant.post, false);
    }
    for id in 1..=21 {
        comment(&publisher, busy.post, id, None);
    }
    vote(&publisher, quiet.post, 22, true);
    let (tx, mut turns) = tokio::sync::mpsc::channel(64);
    reader.forum_catalog.discussion_turns.set(tx).unwrap();
    // Consume the setup wake. Startup does its own initial eligibility scan.
    tokio::time::timeout(
        Duration::from_secs(1),
        reader.forum_catalog.discussion_changed.notified(),
    )
    .await
    .unwrap();
    let worker = reader.clone();
    let start = Instant::now();
    let sync = tokio::spawn(async move { worker.run_discussion_sync().await });
    let (full, full_bytes) = drain(&mut turns, "catch_up", start).await;
    // The hot stream still has 17 comments outstanding when the second
    // grant gets its first turn. A final count alone would miss starvation.
    assert_eq!(&full[..2], &[4, 1]);
    assert_eq!(full.iter().sum::<usize>(), 22);
    assert_eq!(likes(&reader, quiet.post), 1);
    let comments = || {
        reader
            .discussion_session()
            .unwrap()
            .comments(busy.post, None)
            .unwrap()
    };
    assert_eq!(comments().len(), 21);

    let commits = || reader.storage.database().successful_write_commits();
    let before = commits();
    let start = Instant::now();
    reader
        .discussion_session()
        .unwrap()
        .refresh(busy.post)
        .unwrap();
    let (same, same_bytes) = drain(&mut turns, "unchanged_peer", start).await;
    assert_eq!(same, [0, 0]);
    assert_eq!(commits(), before);
    let last = comment(&publisher, busy.post, 23, None);
    let start = Instant::now();
    reader
        .discussion_session()
        .unwrap()
        .refresh(busy.post)
        .unwrap();
    let (delta, delta_bytes) = drain(&mut turns, "one_missing_peer", start).await;
    assert_eq!(delta, [1, 0]);
    assert!(same_bytes < delta_bytes && delta_bytes < full_bytes);
    assert!(comments().iter().any(|row| row.id == last));
    let before = commits();
    // Wait beyond the maximum negotiated retry delay with both ends live.
    assert!(
        tokio::time::timeout(Duration::from_millis(3200), turns.recv())
            .await
            .is_err()
    );
    assert_eq!(commits(), before);
    assert!(!sync.is_finished());
    println!("forum_p5 phase=idle observed_ms=3200 extra_turns=0 receiver_writes=0");
    sync.abort();
    let _ = sync.await;
    close(reader, None).await;
    close(publisher, Some(server)).await;
}
