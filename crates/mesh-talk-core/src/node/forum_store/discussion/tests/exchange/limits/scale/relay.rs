//! Exercise the participant's real admission, accounting and recovery under
//! concurrent chat. Source keys here exercise the store, not 1,000 sockets.
use super::*;
use mesh_talk_protocol::forum::discussion::selective::{
    Evidence, SelectiveGrant,
    relay::{Kind, Page},
};

fn live(grant: &SelectiveGrant, i: u32) -> Evidence {
    let (device, account) = keys(i);
    let text = "x".repeat(MAX_TEXT);
    let header = grant
        .issue_record(
            &device,
            account.certify(&device.public().ed25519_pub),
            [1; 16],
            Action::Comment {
                reply_to: None,
                digest: Sha256::digest(text.as_bytes()).into(),
            },
        )
        .unwrap();
    Evidence::Live { header, text }
}

#[derive(Debug, PartialEq)]
struct Counts {
    items: u32,
    actors: u32,
    senders: u32,
    charged: i64,
    used: i64,
    reserved: i64,
}

fn counts(s: &ForumStore) -> Counts {
    s.read(|db| {
        Ok(db.query_row(
            "SELECT (SELECT count(*) FROM forum_selective_item WHERE account=?1),
                (SELECT count(*) FROM forum_actor WHERE account=?1),
                (SELECT count(*) FROM forum_sender_usage WHERE account=?1),
                (SELECT sum(used) FROM forum_sender_usage WHERE account=?1),
                used,reserved FROM forum_usage WHERE account=?1",
            [s.account],
            |r| {
                Ok(Counts {
                    items: r.get(0)?,
                    actors: r.get(1)?,
                    senders: r.get(2)?,
                    charged: r.get(3)?,
                    used: r.get(4)?,
                    reserved: r.get(5)?,
                })
            },
        )?)
    })
    .unwrap()
}

fn prepare(n: &Arc<Node>) -> SelectiveGrant {
    let api = n.discussion_session().unwrap();
    let post = api
        .publish_selective([1; 16], "relay", &[], false, Audience::Lan)
        .unwrap();
    api.selective_snapshot(post).unwrap().unwrap().grant
}

fn pressure(
    n: Arc<Node>,
    path: std::path::PathBuf,
    g: SelectiveGrant,
    progress: tokio::sync::watch::Sender<u32>,
) -> (SelectiveGrant, Counts) {
    let s = &n.forum_store;
    let sender = keys(10_000).1.public().ed25519_pub;
    let first = live(&g, 0);
    let id = first.header().id();
    assert!(s.import_selective(sender, &first, || true).unwrap());
    let before = counts(s);
    assert_eq!((before.items, before.actors, before.senders), (1, 1, 1));
    let mut peaks = Peaks::default();
    let offer = Page {
        kind: Kind::Live,
        ids: vec![id],
    };
    let start = Instant::now();
    for i in 1..1000 {
        let other = keys(10_000 + i).1.public().ed25519_pub;
        assert!(s.relay_need(&g, &offer, false).unwrap().is_empty());
        // Also exercise a duplicate already in flight when another source won.
        assert!(!s.import_selective(other, &first, || true).unwrap());
    }
    assert_eq!(counts(s), before);
    peaks.sample(&path);
    println!(
        "forum_r5 phase=duplicates sources=1000 items=1 actors=1 senders=1 charged_bytes={} elapsed_ms={}",
        before.charged,
        start.elapsed().as_millis()
    );
    let api = n.discussion_session().unwrap();
    api.retain_selective(&g, &api.selective_item(&g, id).unwrap(), Retention::Relay)
        .unwrap();
    let mut verify = Duration::ZERO;
    let start = Instant::now();
    let mut next = 1u32;
    let rejected = loop {
        assert!(next < 4096, "supplier quota did not stop admission");
        let item = live(&g, next);
        let check = Instant::now();
        assert!(item.valid(&g));
        verify += check.elapsed();
        match s.import_selective(sender, &item, || true) {
            Ok(true) => {}
            Err(LogError::AdmissionRejected(reason))
                if reason == "Discussion storage limit reached" =>
            {
                break item;
            }
            result => panic!("unexpected admission {next}: {result:?}"),
        }
        if next.is_multiple_of(16) {
            progress.send_replace(next);
        }
        peaks.sample(&path);
        next += 1;
    };
    let full = counts(s);
    assert_eq!((full.items, full.actors, full.senders), (next, next, 1));
    assert_eq!(full.charged, before.charged * i64::from(next));
    assert!(full.charged <= 8 * 1024 * 1024 && full.charged + before.charged > 8 * 1024 * 1024);
    let missing = Page {
        kind: Kind::Live,
        ids: vec![rejected.header().id()],
    };
    assert_eq!(s.relay_need(&g, &missing, false).unwrap(), [0]);
    assert_eq!(counts(s), full);
    println!(
        "forum_r5 phase=quota items={next} actors={} senders=1 charged_bytes={} used_bytes={} reserved_bytes={} db_peak={} wal_peak={} combined_peak={} elapsed_ms={} verification_samples={next} verification_us={}",
        full.actors,
        full.charged,
        full.used,
        full.reserved,
        peaks.db,
        peaks.wal,
        peaks.combined,
        start.elapsed().as_millis(),
        verify.as_micros()
    );

    // One saturated supplier must not starve another. Spend the original
    // target's reservation even when its proof arrives by a different path.
    let other = keys(20_000).1.public().ed25519_pub;
    let independent = live(&g, 4097);
    let saved = independent.header().id();
    assert!(s.import_selective(other, &independent, || true).unwrap());
    api.retain_selective(
        &g,
        &api.selective_item(&g, saved).unwrap(),
        Retention::Saved,
    )
    .unwrap();
    let (key, account) = keys(0);
    let deletion = g
        .issue_record(
            &key,
            account.certify(&key.public().ed25519_pub),
            [2; 16],
            Action::Delete { target: id },
        )
        .unwrap();
    let proof = Evidence::Removed {
        header: first.header().clone(),
        deletion: Box::new(deletion),
    };
    assert!(s.import_selective(other, &proof, || true).unwrap());
    assert!(!s.import_selective(sender, &first, || true).unwrap());
    let freed = s.trim_selective(|| true).unwrap();
    assert_eq!(freed, PAGE_SIZE);
    assert!(s.import_selective(sender, &rejected, || true).unwrap());
    assert!(s.relay_need(&g, &missing, false).unwrap().is_empty());
    let final_counts = counts(s);
    assert_eq!(final_counts.items, next + 2 - freed as u32);
    assert_eq!(final_counts.senders, 2);
    assert!(final_counts.reserved < full.reserved);
    (g, final_counts)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "opt-in R5 encrypted profile and chat rehearsal"]
async fn selective_encrypted_capacity() {
    let (root, dest, src, (g, expected)) = mixed_load("forum_r5", 64, prepare, pressure).await;
    let (n, _) = participant(&root.path().join("participant"), 100_001, &dest, &src);
    assert_eq!(counts(&n.forum_store), expected);
    let api = n.discussion_session().unwrap();
    let first = live(&g, 0).header().id();
    assert!(
        api.selective_item(&g, first)
            .unwrap()
            .evidence
            .deletion()
            .is_some()
    );
    assert_eq!(
        api.selective_item(&g, live(&g, 4097).header().id())
            .unwrap()
            .retention,
        Retention::Saved
    );
    println!(
        "forum_r5 phase=recovered trimmed={PAGE_SIZE} retried=1 proof=1 saved=1 items={}",
        expected.items
    );
    n.close_profile().unwrap();
}
