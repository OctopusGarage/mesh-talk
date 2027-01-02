use super::*;
use crate::node::discussion::HISTORY_PAGE;
use std::time::Instant;

// One manual scan, with the supplier's actual continuation and no other
// grants in the directory. Count protocol bytes, not TCP or Noise overhead.
async fn scan(
    reader: &Site,
    source: &Site,
    post: Post,
    phase: &str,
    expected: usize,
) -> (usize, usize) {
    reader.connect(source);
    scan_peer(&reader.node, &source.node.user_id(), post, phase, expected).await
}

pub(super) async fn scan_peer(
    reader: &Arc<Node>,
    peer: &str,
    post: Post,
    phase: &str,
    expected: usize,
) -> (usize, usize) {
    let commits = || reader.storage.database().successful_write_commits();
    let before = commits();
    let start = Instant::now();
    let mut bytes = 0;
    let mut received = 0;
    let mut peak = 0;
    for turns in 1..=256 {
        let turn = reader
            .discussion_session()
            .unwrap()
            .pull_selective(peer, post, 0)
            .await
            .unwrap();
        assert!(turn.bytes <= wire::TURN_BYTES && turn.received <= 3 * HISTORY_PAGE);
        assert_eq!(turn.matched, 1);
        bytes += turn.bytes;
        peak = peak.max(turn.bytes);
        received += turn.received;
        if !turn.pending {
            assert_eq!(received, expected, "{phase}");
            let writes = commits() - before;
            if expected == 0 {
                assert_eq!(writes, 0, "{phase}");
            }
            println!(
                "forum_r5 phase={phase} received={received} turns={turns} bytes={bytes} peak_turn_bytes={peak} receiver_writes={writes} elapsed_ms={}",
                start.elapsed().as_millis()
            );
            return (turns, bytes);
        }
    }
    panic!("{phase} exceeded one peer budget");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "opt-in R5 authenticated multi-page relay rehearsal"]
async fn selective_relay_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = Site::start(root, 10, true).await;
    let carrier = Site::start(root, 20, true).await;
    let reader = Site::start(root, 30, false).await;
    let fresh = Site::start(root, 40, false).await;
    let post = source
        .api()
        .publish_selective([1; 16], "portable post", &[], false, Audience::Lan)
        .unwrap();
    source
        .node
        .nearby_choose_carry(&source.node.user_id(), post.id, 1, true)
        .unwrap();
    let author = source.node.account_id();
    let g = carrier.join(&source, post, &author).await;
    for site in [&reader, &fresh] {
        assert_eq!(site.join(&source, post, &author).await, g);
    }
    source.api().set_selective_choices(&g, true, true).unwrap();
    let mut ids: Vec<_> = (1u128..=260)
        .map(|i| {
            source
                .api()
                .write_selective(
                    &g,
                    i.to_le_bytes(),
                    &DiscussionIntent::Comment {
                        text: format!("comment {i:03}"),
                        reply_to: None,
                    },
                )
                .unwrap()
        })
        .collect();
    ids.sort_unstable();
    // 256 candidates per proof scan. No removal IDs anywhere, so
    // only one proof pass. Follow with four bodies per turn.
    let (turns, cold) = scan(&carrier, &source, post, "cold", 260).await;
    assert_eq!(turns, 66);
    // With a fixed window, a cold peer requests the first four on
    // each visit. Beat even the raw ID payload of that schedule.
    let fixed_ids: usize = (0..ids.len())
        .step_by(HISTORY_PAGE)
        .map(|start| (ids.len() - start).min(v5::PAGE_IDS))
        .sum();
    let fixed_bytes = fixed_ids * size_of::<Id>();
    assert!(cold < fixed_bytes);
    println!("forum_r5 phase=fixed_reference ids={fixed_ids} id_bytes={fixed_bytes}");
    let (turns, warm) = scan(&carrier, &source, post, "unchanged", 0).await;
    assert_eq!(turns, 4);
    assert!(warm < cold);
    for &id in &ids[..192] {
        carrier.select(&g, id);
    }
    carrier
        .api()
        .set_selective_choices(&g, false, true)
        .unwrap();
    source.stop().await;
    carrier.stop().await;
    let carrier = Site::start(root, 20, false).await;
    scan(&reader, &carrier, post, "offline_author", 192).await;
    assert!(reader.api().selective_item(&g, ids[192]).is_err());
    let source = Site::start(root, 10, false).await;
    let (_, overlap) = scan(&reader, &source, post, "overlap", 68).await;
    assert!(warm < overlap && overlap < cold);
    // All proofs are in the first 256 candidates. The final, empty
    // replacement page must not suppress the missing-proof pass.
    for (i, &target) in ids[..64].iter().enumerate() {
        source
            .api()
            .write_selective(
                &g,
                (1000 + i as u128).to_le_bytes(),
                &DiscussionIntent::Delete { target },
            )
            .unwrap();
    }
    scan(&reader, &source, post, "replace", 64).await;
    scan(&fresh, &source, post, "proof_before_body", 260).await;
    source.stop().await;
    scan(&reader, &carrier, post, "stale", 0).await;
    for site in [&reader, &fresh] {
        for &id in &ids[..64] {
            assert!(
                site.api()
                    .selective_item(&g, id)
                    .unwrap()
                    .evidence
                    .deletion()
                    .is_some()
            );
        }
    }
    carrier.stop().await;
    reader.stop().await;
    fresh.stop().await;
}
