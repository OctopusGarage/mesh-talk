//! Opt-in mixed load for legacy and selective discussions. Only the fixture creates keys. No unbounded vector
//! of actors, no replacement schema, no larger quotas or disabled checks.
use super::*;
use crate::{
    discovery::{Announce, DiscoveryVisibility, scope::LanInterface},
    node::{ReceivedDm, test_support::node_with_files},
};
use std::time::{Duration, Instant};
use tokio::{net::TcpListener, sync::mpsc::UnboundedReceiver};

mod relay;

fn participant(
    dir: &Path,
    index: u32,
    own: &Announce,
    peer: &Announce,
) -> (Arc<Node>, UnboundedReceiver<ReceivedDm>) {
    let (key, account) = keys(index);
    let (node, rx, _) = node_with_files(dir, key, account, peer);
    node.configure_privacy(
        dir,
        "pw",
        own,
        Arc::new(DiscoveryVisibility::with_inventory(true, || {
            vec![LanInterface {
                address: std::net::Ipv4Addr::LOCALHOST.into(),
                prefix: 8,
                index: Some(1),
            }]
        })),
    )
    .unwrap();
    node.set_forum_host_guard(|| true);
    (node, rx)
}

fn proof(index: u32, port: u16) -> Announce {
    let (key, account) = keys(index);
    Announce::new_with_account(&key, &account, "load", port)
}

// Discovery normally keeps both routes current. The two delivery workers
// own initial transfer, retry and receipts, including during long runs.
async fn chat(
    sender: &Arc<Node>,
    reader: &Arc<Node>,
    receiver: &mut UnboundedReceiver<ReceivedDm>,
    ports: (u16, u16),
    index: usize,
) -> (u128, u128) {
    for (node, peer) in [
        (sender, proof(100_001, ports.0)),
        (reader, proof(100_002, ports.1)),
    ] {
        node.roster.lock().unwrap().update(
            &peer,
            std::net::Ipv4Addr::LOCALHOST.into(),
            &node.user_id(),
        );
    }
    let body = format!("concurrent message {index}");
    let target = reader.account_id();
    let start = Instant::now();
    let mut accepted = None;
    tokio::time::timeout(crate::node::route_timing::MAX_CONTROL_DEADLINE, async {
        let id = sender
            .enqueue_to_account(&target, body.as_bytes(), None)
            .await
            .unwrap();
        let local = start.elapsed().as_micros();
        accepted = Some(id);
        assert_eq!(receiver.recv().await.unwrap().text, body.as_bytes());
        (local, start.elapsed().as_micros())
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "DM {index} timed out, enqueued={}, status={:?}",
            accepted.is_some(),
            accepted.and_then(|id| sender.delivery_status(id))
        )
    })
}

fn report(suite: &str, phase: &str, samples: Vec<(u128, u128)>) {
    assert!(!samples.is_empty(), "no chat samples for {phase}");
    let (enqueue, received): (Vec<_>, Vec<_>) = samples.into_iter().unzip();
    for (event, mut values) in [("enqueue", enqueue), ("received", received)] {
        values.sort_unstable();
        let quantile = |pct: usize| values[(values.len() * pct).div_ceil(100) - 1];
        println!(
            "{suite} phase={phase} event={event} dm_samples={} p50_us={} p95_us={} p99_us={} over_20s={}",
            values.len(),
            quantile(50),
            quantile(95),
            quantile(99),
            values.iter().filter(|v| **v > 20_000_000).count()
        );
    }
}

#[derive(Default)]
struct Peaks {
    db: u64,
    wal: u64,
    combined: u64,
}

impl Peaks {
    fn sample(&mut self, root: &Path) {
        let db = root.join("profile.db").metadata().unwrap().len();
        let wal = root.join("profile.db-wal").metadata().unwrap().len();
        self.db = self.db.max(db);
        self.wal = self.wal.max(wal);
        self.combined = self.combined.max(db + wal);
    }
}

fn load(
    n: Arc<Node>,
    root: std::path::PathBuf,
    grants: Vec<Grant>,
    count: u32,
    progress: tokio::sync::watch::Sender<u32>,
) -> (Vec<Grant>, u32, Import) {
    let store = &n.forum_store;
    let mut peaks = Peaks::default();
    let mut accepted = 0;
    let mut expected = vec![0; grants.len()];
    let mut first = None;
    let start = Instant::now();
    for i in 0..count {
        let slot = i as usize % grants.len();
        let page = actor_page(&grants[slot], i);
        match store.merge_peer(&page, || true) {
            Ok((tip, true)) => {
                assert_eq!(tip, page.page.tip);
                accepted += 1;
                expected[slot] += 1;
                if i == 0 {
                    first = Some(page);
                }
            }
            Err(LogError::AdmissionRejected(reason))
                if reason == "Discussion storage limit reached" =>
            {
                if accepted == i {
                    assert_eq!(store.peer_since(page.source).unwrap().0, Cursor::default());
                    assert_eq!(
                        store
                            .peer_need(page.source, page.expected, &page.page)
                            .unwrap(),
                        page.needed
                    );
                }
            }
            other => panic!("unexpected admission {i}: {other:?}"),
        }
        peaks.sample(&root);
        if i.is_multiple_of(count.div_ceil(64)) {
            progress.send_replace(i + 1);
        }
        if (i + 1).is_multiple_of(10_000) {
            println!(
                "forum_p5 posts={} attempted={} accepted={accepted} elapsed_ms={}",
                grants.len(),
                i + 1,
                start.elapsed().as_millis()
            );
        }
    }
    let elapsed = start.elapsed();
    for (grant, total) in grants.iter().zip(expected) {
        assert_eq!(
            store
                .discussion_snapshot(grant.post)
                .unwrap()
                .unwrap()
                .known_likes,
            total
        );
    }
    let (used, reserve, checkpoints) = store
        .read(|db| {
            Ok(db.query_row(
                "SELECT used,reserved,(SELECT count(*) FROM forum_peer_cursor WHERE account=?1)
         FROM forum_usage WHERE account=?1",
                [store.account],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, u32>(2)?,
                    ))
                },
            )?)
        })
        .unwrap();
    assert_eq!(checkpoints, accepted.min(1024));
    assert!(used + reserve <= 64 * 1024 * 1024);
    println!(
        "forum_p5 phase=admission posts={} attempted={count} accepted={accepted} rejected={} duration_ms={} used_bytes={used} reserved_bytes={reserve} db_peak={} wal_peak={} combined_peak={} checkpoints={checkpoints}",
        grants.len(),
        count - accepted,
        elapsed.as_millis(),
        peaks.db,
        peaks.wal,
        peaks.combined
    );
    (grants, accepted, first.unwrap())
}

// Enumerate retained actor tips as a different provider would. The receiving
// profile has the evidence but no checkpoint for this supplier.
fn unchanged(store: &ForumStore, grants: &[Grant], expected: u32) {
    let writes = store.storage.database().successful_write_commits();
    let start = Instant::now();
    let mut actors = 0;
    let mut windows = 0;
    for grant in grants {
        let mut after = None;
        loop {
            let (streams, more) = store.carried_streams(&grant.id(), &[0; 32], after).unwrap();
            windows += 1;
            for (actor, tip) in streams {
                let source = Source {
                    grant: grant.id(),
                    actor,
                    sender: [91; 32],
                    device: [92; 32],
                };
                assert!(store.has_carried_prefix(source, tip).unwrap());
                actors += 1;
                after = Some(actor);
            }
            if !more {
                break;
            }
            assert!(windows <= expected + grants.len() as u32);
        }
    }
    assert_eq!(actors, expected);
    assert_eq!(store.storage.database().successful_write_commits(), writes);
    println!(
        "forum_p5 phase=unchanged posts={} actors={actors} windows={windows} writes=0 duration_ms={}",
        grants.len(),
        start.elapsed().as_millis()
    );
}

fn repair(store: &ForumStore, grant: &Grant, first: Import) {
    let (key, account) = keys(0);
    let id = first.needed[0];
    let cancel = signed(
        &key,
        &account,
        grant,
        Action::Vote {
            liked: false,
            parents: vec![id],
        },
    );
    let source = first.source;
    let likes = || {
        store
            .discussion_snapshot(grant.post)
            .unwrap()
            .unwrap()
            .known_likes
    };
    let before = likes();
    let start = Instant::now();
    let (cursor, repair) = store.peer_since(source).unwrap();
    assert!(repair.is_none());
    let mut records = vec![];
    if cursor == Cursor::default() {
        records.push(first.rows[0].record.clone());
    }
    records.push(cancel);
    let mut page = packet(source, cursor, records);
    page.needed = store.peer_need(source, cursor, &page.page).unwrap();
    assert_eq!(page.needed.len(), 1);
    page.rows.retain(|r| page.needed.contains(&r.record.id()));
    assert_eq!(
        store.merge_peer(&page, || true).unwrap(),
        (page.page.tip, true)
    );
    assert_eq!(likes(), before - 1);
    println!(
        "forum_p5 phase=one_missing inventory={} needed=1 duration_us={}",
        page.page.ids.len(),
        start.elapsed().as_micros()
    );
}

async fn mixed_load<T: Send + 'static, R: Send + 'static>(
    suite: &str,
    samples: usize,
    prepare: impl FnOnce(&Arc<Node>) -> T,
    run: impl FnOnce(Arc<Node>, std::path::PathBuf, T, tokio::sync::watch::Sender<u32>) -> R
    + Send
    + 'static,
) -> (Arc<tempfile::TempDir>, Announce, Announce, R) {
    let root = Arc::new(tempfile::tempdir().unwrap());
    let path = root.path().join("participant");
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let dest = proof(100_001, port);
    let sender_socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ports = (port, sender_socket.local_addr().unwrap().port());
    let src = proof(100_002, ports.1);
    let (node, mut rx) = participant(&path, 100_001, &dest, &src);
    let (sender, _) = participant(&root.path().join("sender"), 100_002, &src, &dest);
    let mut hosts = tokio::task::JoinSet::new();
    hosts.spawn(node.clone().run_inbound_connections_for_test(socket));
    hosts.spawn(
        sender
            .clone()
            .run_inbound_connections_for_test(sender_socket),
    );
    hosts.spawn(node.clone().run_delivery_loop());
    hosts.spawn(sender.clone().run_delivery_loop());
    let fixture = prepare(&node);
    let mut baseline = Vec::new();
    for i in 0..samples {
        baseline.push(chat(&sender, &node, &mut rx, ports, i).await);
    }
    report(suite, "baseline", baseline);
    let (progress, mut observed) = tokio::sync::watch::channel(0);
    let busy = node.clone();
    // The blocking writer must keep its directory alive even on a chat failure.
    let profile = root.clone();
    let work = tokio::task::spawn_blocking(move || {
        run(busy, profile.path().join("participant"), fixture, progress)
    });
    let mut concurrent = Vec::new();
    while observed.changed().await.is_ok() {
        if work.is_finished() {
            break;
        }
        let i = *observed.borrow_and_update();
        concurrent.push(chat(&sender, &node, &mut rx, ports, i as usize + samples).await);
    }
    let result = work.await.unwrap();
    report(suite, "during_admission", concurrent);
    hosts.abort_all();
    while let Some(result) = hosts.join_next().await {
        assert!(result.unwrap_err().is_cancelled());
    }
    if let Some(task) = node.retire_prepared_sync_views() {
        task.await.unwrap();
    }
    node.clear_delivery_observations();
    tokio::time::timeout(Duration::from_secs(15), node.runtime_work.drain())
        .await
        .unwrap();
    node.close_profile().unwrap();
    (root, dest, src, result)
}

async fn layout(count: u32, posts: u8) -> u32 {
    let samples = if count == 100_000 { 64 } else { 8 };
    let (root, dest, src, (grants, accepted, first)) = mixed_load(
        "forum_p5",
        samples,
        |node| {
            (1..=posts)
                .map(|i| {
                    let grant = create(node, i);
                    node.discussion_session()
                        .unwrap()
                        .set_choices(
                            grant.post,
                            DiscussionChoices {
                                carry: true,
                                ..ENABLED
                            },
                        )
                        .unwrap();
                    grant
                })
                .collect()
        },
        move |node, path, grants, progress| load(node, path, grants, count, progress),
    )
    .await;
    let path = root.path().join("participant");
    let start = Instant::now();
    let (node, _) = participant(&path, 100_001, &dest, &src);
    let reopen = start.elapsed();
    let store = &node.forum_store;
    let start = Instant::now();
    let snapshot = store.discussion_snapshot(grants[0].post).unwrap().unwrap();
    assert!(snapshot.known_likes > 0);
    let first_likes = snapshot.known_likes;
    assert!(
        store
            .discussion_comments(&grants[0].id(), None)
            .unwrap()
            .comments
            .is_empty()
    );
    println!(
        "forum_p5 phase=reopen posts={posts} open_ms={} first_page_us={}",
        reopen.as_millis(),
        start.elapsed().as_micros()
    );
    let total = first_likes
        + grants
            .iter()
            .skip(1)
            .map(|g| {
                store
                    .discussion_snapshot(g.post)
                    .unwrap()
                    .unwrap()
                    .known_likes
            })
            .sum::<u32>();
    assert_eq!(total, accepted);
    unchanged(store, &grants, accepted);
    repair(store, &grants[0], first);
    accepted
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "opt-in encrypted forum rehearsal, set MESH_TALK_FORUM_ACCOUNTS=100000 for P5"]
async fn encrypted_forum_scale() {
    let count = std::env::var("MESH_TALK_FORUM_ACCOUNTS")
        .unwrap_or_else(|_| "128".into())
        .parse()
        .unwrap();
    assert!([128, 1025, 100_000].contains(&count));
    let concentrated = layout(count, 1).await;
    let spread = layout(count, 64).await;
    if count == 100_000 {
        assert!(0 < concentrated && concentrated < spread && spread < count);
    } else {
        assert_eq!((concentrated, spread), (count, count));
    }
}
