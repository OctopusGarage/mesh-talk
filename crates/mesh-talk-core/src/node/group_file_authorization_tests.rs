//! Exact outgoing entitlement must not rebuild the channel history per check.
use super::*;
use crate::{eventlog::Author, identity::device::DeviceIdentity};
use std::sync::Arc;

fn node(path: &std::path::Path) -> Arc<Node> {
    std::fs::create_dir_all(path).unwrap();
    let (dm, _) = tokio::sync::mpsc::unbounded_channel();
    let (group, _) = tokio::sync::mpsc::unbounded_channel();
    let (files, _) = tokio::sync::mpsc::unbounded_channel();
    Node::open(
        DeviceIdentity::generate(),
        Arc::new(Mutex::new(crate::discovery::Roster::default())),
        dm,
        group,
        files,
        &path.join("events.log"),
        &path.join("sent.log"),
        "pw",
    )
    .unwrap()
}

fn append_history(node: &Node, channel: ConversationId, count: usize) -> EventId {
    let author = Author::from_ed25519(node.identity.public().ed25519_pub);
    let mut log = node.log.lock().unwrap();
    let mut first = None;
    for _ in 0..count {
        let (parents, lamport) = log.prepare(&channel).unwrap();
        let sequence = log.next_sequence(&channel, &author).unwrap();
        let event = Event::new(
            &node.identity,
            channel,
            sequence,
            parents,
            lamport,
            1,
            EventKind::Message,
            vec![7; 8192],
        );
        first.get_or_insert(event.id);
        log.append(event).unwrap();
    }
    first.unwrap()
}

fn settle_contains(
    node: &Node,
    channel: ConversationId,
    event: EventId,
    peer: &PublicIdentity,
) -> bool {
    for _ in 0..4096 {
        match node.group_file_outgoing_contains(channel, event, peer) {
            Ok(allowed) => return allowed,
            Err(LogError::StaleCursor) => {}
            Err(error) => panic!("outgoing entitlement preparation failed: {error}"),
        }
    }
    panic!("exact outgoing entitlement did not finish bounded preparation")
}

#[tokio::test]
async fn group_file_exact_outgoing_warm_checks_do_not_hydrate_32_or_128_messages() {
    for count in [32, 128] {
        let root = tempfile::tempdir().unwrap();
        let node = node(root.path());
        let peer = DeviceIdentity::generate();
        let channel = node
            .create_channel("File custody", vec![peer.public()])
            .await
            .unwrap();
        let event = append_history(&node, channel, count);
        crate::node::test_support::settle_group_metadata(&node, channel);
        assert!(settle_contains(&node, channel, event, &peer.public()));
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        for _ in 0..3 {
            assert!(
                node.group_file_outgoing_contains(channel, event, &peer.public())
                    .unwrap()
            );
        }
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before,
            "warm exact outgoing checks must not re-read {count} Message bodies"
        );
    }
}

#[tokio::test]
async fn group_file_exact_outgoing_revalidates_unapplied_leave() {
    let root = tempfile::tempdir().unwrap();
    let node = node(root.path());
    let peer = DeviceIdentity::generate();
    let channel = node
        .create_channel("File custody", vec![peer.public()])
        .await
        .unwrap();
    let event = append_history(&node, channel, 128);
    crate::node::test_support::settle_group_metadata(&node, channel);
    assert!(settle_contains(&node, channel, event, &peer.public()));
    let leave = {
        let log = node.log.lock().unwrap();
        let (parents, lamport) = log.prepare(&channel).unwrap();
        Event::new(
            &peer,
            channel,
            1,
            parents,
            lamport,
            1,
            EventKind::ChannelLeave,
            vec![],
        )
    };
    node.log.lock().unwrap().append(leave).unwrap();
    crate::node::test_support::settle_group_metadata(&node, channel);
    let oracle = node
        .sync_store(&peer.public())
        .lock()
        .unwrap()
        .authorized_event_ids(&channel)
        .unwrap()
        .contains(&event);
    assert_eq!(
        settle_contains(&node, channel, event, &peer.public()),
        oracle,
        "terminal closing ancestry keeps the existing historical entitlement"
    );
    let after_leave = append_history(&node, channel, 1);
    assert!(
        !matches!(
            node.group_file_outgoing_contains(channel, after_leave, &peer.public()),
            Ok(true)
        ),
        "a new event outside the terminal ancestry must not inherit an old positive grant"
    );
    crate::node::test_support::settle_group_metadata(&node, channel);
    assert!(!settle_contains(
        &node,
        channel,
        after_leave,
        &peer.public()
    ));
}

#[tokio::test]
async fn group_file_exact_outgoing_retains_at_most_four_prepared_recipient_views() {
    let root = tempfile::tempdir().unwrap();
    let node = node(root.path());
    let peers: Vec<_> = (0..5).map(|_| DeviceIdentity::generate()).collect();
    let channel = node
        .create_channel(
            "File custody",
            peers.iter().map(DeviceIdentity::public).collect(),
        )
        .await
        .unwrap();
    let event = append_history(&node, channel, 32);
    crate::node::test_support::settle_group_metadata(&node, channel);
    for peer in &peers {
        assert!(settle_contains(&node, channel, event, &peer.public()));
        assert!(node.group_file_delivery.authorization.lock().unwrap().len() <= 4);
    }
    assert_eq!(
        node.group_file_delivery.authorization.lock().unwrap().len(),
        4
    );
    assert!(
        settle_contains(&node, channel, event, &peers[0].public()),
        "an evicted scope can prepare again without changing entitlement"
    );
    assert_eq!(
        node.group_file_delivery.authorization.lock().unwrap().len(),
        4
    );
}

#[tokio::test]
async fn group_file_five_cold_interleaved_scopes_finish_without_discarding_pending_work() {
    let root = tempfile::tempdir().unwrap();
    let node = node(root.path());
    let peers: Vec<_> = (0..5).map(|_| DeviceIdentity::generate()).collect();
    let channel = node
        .create_channel(
            "Interleaved custody",
            peers.iter().map(DeviceIdentity::public).collect(),
        )
        .await
        .unwrap();
    let event = append_history(&node, channel, 128);
    crate::node::test_support::settle_group_metadata(&node, channel);
    let mut completed = [false; 5];
    for _ in 0..512 {
        for (index, peer) in peers.iter().enumerate() {
            // Finished recipients model queued jobs in their held cooldown;
            // other scopes get one bounded turn before rotation.
            if completed[index] {
                continue;
            }
            match node.group_file_outgoing_contains(channel, event, &peer.public()) {
                Ok(true) => completed[index] = true,
                Err(LogError::StaleCursor) => {}
                Ok(false) => panic!("an established recipient lost exact source entitlement"),
                Err(error) => panic!("interleaved custody preparation failed: {error}"),
            }
            assert!(node.group_file_delivery.authorization.lock().unwrap().len() <= 4);
        }
        if completed.iter().all(|done| *done) {
            break;
        }
    }
    assert!(
        completed.iter().all(|done| *done),
        "every cold scope must progress under the four-view limit: {completed:?}"
    );
}

#[tokio::test]
async fn group_file_periodic_retry_finishes_orphan_pending_views_and_becomes_idle() {
    let root = tempfile::tempdir().unwrap();
    let node = node(root.path());
    let peers: Vec<_> = (0..4).map(|_| DeviceIdentity::generate()).collect();
    let channel = node
        .create_channel(
            "Orphan custody",
            peers.iter().map(DeviceIdentity::public).collect(),
        )
        .await
        .unwrap();
    let event = append_history(&node, channel, 128);
    crate::node::test_support::settle_group_metadata(&node, channel);
    for peer in &peers {
        assert!(matches!(
            node.group_file_outgoing_contains(channel, event, &peer.public()),
            Err(LogError::StaleCursor)
        ));
    }
    assert!(node.group_file_delivery.jobs.lock().unwrap().is_empty());
    assert_eq!(
        node.group_file_delivery.authorization.lock().unwrap().len(),
        4
    );
    for _ in 0..512 {
        // No manifest/job can revisit these views. The existing periodic
        // owner must discharge their admitted finite preparation itself.
        node.retry_group_file_delivery().await;
        if node
            .group_file_delivery
            .authorization
            .lock()
            .unwrap()
            .values()
            .all(|view| view.ready)
        {
            break;
        }
    }
    assert!(
        node.group_file_delivery
            .authorization
            .lock()
            .unwrap()
            .values()
            .all(|view| view.ready),
        "orphan pending preparation must not be stranded outside the job queue"
    );
    assert!(
        !node.group_file_work_pending(),
        "completed orphan preparation must permit idle cadence"
    );
}

#[tokio::test]
async fn group_file_periodic_retry_retires_invalid_orphans_before_new_scope_admission() {
    let root = tempfile::tempdir().unwrap();
    let node = node(root.path());
    let peers: Vec<_> = (0..5).map(|_| DeviceIdentity::generate()).collect();
    let old = node
        .create_channel(
            "Removed custody",
            peers[..4].iter().map(DeviceIdentity::public).collect(),
        )
        .await
        .unwrap();
    let fresh = node
        .create_channel("Current custody", vec![peers[4].public()])
        .await
        .unwrap();
    let old_event = append_history(&node, old, 128);
    let fresh_event = append_history(&node, fresh, 128);
    crate::node::test_support::settle_group_metadata(&node, old);
    crate::node::test_support::settle_group_metadata(&node, fresh);
    for peer in &peers[..4] {
        assert!(matches!(
            node.group_file_outgoing_contains(old, old_event, &peer.public()),
            Err(LogError::StaleCursor)
        ));
    }
    node.log.lock().unwrap().drop_conversation(&old).unwrap();
    for _ in 0..16 {
        node.retry_group_file_delivery().await;
    }
    assert!(
        !node
            .group_file_delivery
            .authorization
            .lock()
            .unwrap()
            .keys()
            .any(|key| key.0 == *old.as_bytes()),
        "invalid source views must be released even when their jobs never existed"
    );
    assert!(settle_contains(
        &node,
        fresh,
        fresh_event,
        &peers[4].public()
    ));
    assert!(!node.group_file_work_pending());
}

struct QueuedFixture {
    _root: tempfile::TempDir,
    node: Arc<Node>,
    channel: ConversationId,
    manifest: EventId,
    file: ConversationId,
    peers: Vec<DeviceIdentity>,
}

async fn queued_fixture() -> QueuedFixture {
    queued_fixture_with_size(128).await
}

async fn queued_fixture_with_size(bytes: usize) -> QueuedFixture {
    let root = tempfile::tempdir().unwrap();
    let node = node(root.path());
    let peers: Vec<_> = (0..5).map(|_| DeviceIdentity::generate()).collect();
    let channel = node
        .create_channel(
            "Queued custody",
            peers.iter().map(DeviceIdentity::public).collect(),
        )
        .await
        .unwrap();
    append_history(&node, channel, 128);
    // These are legacy accepted members. Authentication supplies each original
    // device proof without changing the group's existing admission contract.
    for peer in &peers {
        let account = crate::identity::account::Account::generate();
        let proof = Announce::new_with_account(peer, &account, "Custody recipient", 47479);
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
    }
    node.cached_peer_snapshot_async().await.unwrap();
    crate::node::test_support::settle_group_metadata(&node, channel);
    let source = root.path().join("queued.bin");
    std::fs::write(&source, vec![7; bytes]).unwrap();
    let (manifest, file) = node
        .enqueue_file_channel_progress_expiring_if(
            channel,
            &source,
            crate::file::FileKind::File,
            |_| {},
            None,
            |commit| commit(),
        )
        .await
        .unwrap();
    crate::node::test_support::settle_group_metadata(&node, channel);
    let mut previous = 0;
    for _ in 0..1024 {
        match node.queue_group_file_delivery(file, manifest) {
            Ok(()) | Err(LogError::StaleCursor) => {}
            Err(error) => panic!("group queue admission failed: {error}"),
        }
        let count = node.group_file_delivery.jobs.lock().unwrap().len();
        assert!(
            count >= previous,
            "prepared recipient jobs must not disappear during refill"
        );
        previous = count;
        if count == 5 {
            break;
        }
    }
    assert_eq!(
        node.group_file_delivery.jobs.lock().unwrap().len(),
        5,
        "refill must reach the fifth recipient after the first four were queued"
    );
    QueuedFixture {
        _root: root,
        node,
        channel,
        manifest,
        file,
        peers,
    }
}

#[tokio::test]
async fn group_file_authorization_ready_resumes_cold_discovery_before_its_deadline() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    // Reconstruct the same durable offer with cold runtime-only scheduling state.
    node.group_file_delivery.jobs.lock().unwrap().clear();
    node.group_file_delivery
        .authorization
        .lock()
        .unwrap()
        .clear();
    *node.group_file_delivery.scan.lock().unwrap() = GroupFileScan::default();
    assert!(matches!(
        node.refill_group_file_delivery(),
        Err(LogError::StaleCursor)
    ));
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .deferred
            .is_none(),
        "actual finite preparation must not acquire a blocked discovery hold"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    assert!(node.group_file_delivery.jobs.lock().unwrap().is_empty());
    assert!(
        node.group_file_delivery
            .authorization
            .lock()
            .unwrap()
            .values()
            .any(|view| !view.ready)
    );
    for _ in 0..512 {
        node.retry_group_file_delivery().await;
        if !node.group_file_delivery.jobs.lock().unwrap().is_empty() {
            break;
        }
    }
    assert!(
        std::time::Instant::now() < deadline,
        "local preparation must resume discovery before its blocked retry deadline"
    );
    assert!(
        !node.group_file_delivery.jobs.lock().unwrap().is_empty(),
        "actual authorization readiness must hand off to discovery without an existing job waiter"
    );
}

#[tokio::test]
async fn group_file_authorization_ready_fences_an_older_failed_discovery_probe() {
    use futures_util::FutureExt;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    node.group_file_delivery.jobs.lock().unwrap().clear();
    node.group_file_delivery
        .authorization
        .lock()
        .unwrap()
        .clear();
    *node.group_file_delivery.scan.lock().unwrap() = GroupFileScan::default();
    append_history(node, fixture.channel, 1);
    let published = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = published.clone();
    let weak = Arc::downgrade(node);
    let manifest = fixture.manifest;
    let channel = fixture.channel;
    let peer = fixture.peers[0].public();
    *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, stage| {
        if stage != "group_file_discovery_deferred_before_publish" {
            return;
        }
        let node = weak.upgrade().unwrap();
        crate::node::test_support::settle_group_metadata(&node, channel);
        while node.group_file_notify.notified().now_or_never().is_some() {}
        for _ in 0..512 {
            // Finish the exact real prepared view while the old failed queue
            // probe has returned but before it can publish its blocked hold.
            if node
                .group_file_outgoing_contains(channel, manifest, &peer)
                .unwrap_or(false)
            {
                observed.store(true, Ordering::SeqCst);
                break;
            }
        }
    }));
    assert!(matches!(
        node.refill_group_file_delivery(),
        Err(LogError::StaleCursor)
    ));
    assert!(
        published.load(Ordering::SeqCst),
        "the inline authorization owner must actually publish readiness"
    );
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .deferred
            .is_none(),
        "an older failed discovery probe cannot reinstall a hold after authorization readiness"
    );
    assert!(
        node.group_file_notify.notified().now_or_never().is_some(),
        "actual authorization readiness retains a wake without a job or deferred marker"
    );
    *node.account_client_test_hook.lock().unwrap() = None;
    assert!(
        node.group_file_outgoing_contains(channel, manifest, &fixture.peers[0].public())
            .unwrap()
    );
    assert!(
        node.group_file_notify.notified().now_or_never().is_none(),
        "an unchanged warm authorization check must not republish readiness"
    );
}

#[tokio::test]
async fn group_file_checkpoint_only_readiness_retains_a_wake_before_deferred_installation() {
    use futures_util::FutureExt;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    node.group_file_delivery.jobs.lock().unwrap().clear();
    node.group_file_delivery
        .authorization
        .lock()
        .unwrap()
        .clear();
    *node.group_file_delivery.scan.lock().unwrap() = GroupFileScan::default();
    append_history(node, fixture.channel, 1);
    let published = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = published.clone();
    let weak = Arc::downgrade(node);
    let channel = fixture.channel;
    *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, stage| {
        if stage != "group_file_discovery_deferred_before_publish" {
            return;
        }
        let node = weak.upgrade().unwrap();
        assert!(node.group_file_delivery.jobs.lock().unwrap().is_empty());
        assert!(
            node.group_file_delivery
                .authorization
                .lock()
                .unwrap()
                .is_empty()
        );
        assert!(
            node.group_file_delivery
                .scan
                .lock()
                .unwrap()
                .deferred
                .is_none()
        );
        while node.group_file_notify.notified().now_or_never().is_some() {}
        // Only the canonical checkpoint owner publishes readiness here: there
        // is no admitted job or authorization preparation to supply another wake.
        crate::node::test_support::settle_group_metadata(&node, channel);
        assert!(
            node.group_file_delivery
                .authorization
                .lock()
                .unwrap()
                .is_empty()
        );
        observed.store(true, Ordering::SeqCst);
    }));
    assert!(matches!(
        node.refill_group_file_delivery(),
        Err(LogError::StaleCursor)
    ));
    assert!(published.load(Ordering::SeqCst));
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .deferred
            .is_none(),
        "the older failed probe cannot reinstall a hold after checkpoint readiness"
    );
    assert!(
        node.group_file_notify.notified().now_or_never().is_some(),
        "actual checkpoint publication must retain a discovery wake before a deferred marker exists"
    );
    *node.account_client_test_hook.lock().unwrap() = None;
    let reads = node.received_files.lock().unwrap().body_reads();
    let _ = node.refill_group_file_delivery();
    assert!(
        node.received_files.lock().unwrap().body_reads() > reads,
        "the retained wake permits immediate recovery without waiting for sparse repair"
    );
}

#[tokio::test]
async fn group_file_full_queue_request_survives_older_discovery_eof() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let queue = &node.group_file_delivery.jobs;
    let (key, job) = queue
        .lock()
        .unwrap()
        .iter()
        .next()
        .map(|(key, job)| (*key, job.clone()))
        .unwrap();
    assert!(settle_job(node, &job));
    // Simulate a second completion that passed its preflight before the first
    // committed. Both jobs retire, but only the first changes visible progress.
    let progress = node.subscribe_file_changes();
    let generation = || *progress.borrow();
    let initial = generation();
    assert!(node.settle_group_file_dispatch(&key, &job).unwrap());
    assert_eq!(generation(), initial.wrapping_add(1));
    assert!(queue.lock().unwrap().insert(key, job.clone()).is_none());
    assert!(node.settle_group_file_dispatch(&key, &job).unwrap());
    assert!(!queue.lock().unwrap().contains_key(&key));
    assert!(node.group_custody_pending(fixture.manifest));
    assert_eq!(generation(), initial.wrapping_add(1));
    let recipient = fixture
        .peers
        .iter()
        .find(|peer| peer.public() == job.recipient)
        .unwrap();
    let proof = node.historical_author(&job.recipient.ed25519_pub).unwrap();
    let request = Decision {
        file: fixture.file,
        manifest: fixture.manifest,
        sender: node.identity.public(),
        recipient: job.recipient.clone(),
        sender_account: Some(node.account_id()),
        recipient_account: proof.account_id().unwrap(),
        decision: ReceiveDecision::Accepted,
        completion: None,
    }
    .event(recipient, 1)
    .unwrap();
    let requested_id = request.id;
    let injected = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cut = injected.clone();
    let weak = Arc::downgrade(node);
    let target = job.recipient.clone();
    *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, stage| {
        if stage != "group_file_refill_before_publish" || cut.swap(true, Ordering::SeqCst) {
            return;
        }
        let node = weak.upgrade().unwrap();
        {
            let mut jobs = node.group_file_delivery.jobs.lock().unwrap();
            let template = jobs.values().next().unwrap().clone();
            for number in 0..MAX_GROUP_FILE_JOBS {
                if jobs.len() == MAX_GROUP_FILE_JOBS {
                    break;
                }
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&(number as u64).to_le_bytes());
                let manifest = EventId::new(bytes);
                jobs.insert(
                    (manifest, template.recipient.ed25519_pub),
                    GroupFileUpload {
                        manifest,
                        ..template.clone()
                    },
                );
            }
            assert_eq!(jobs.len(), MAX_GROUP_FILE_JOBS);
            assert!(!jobs.contains_key(&key));
        }
        // A genuinely authenticated request arrives after this scan's old
        // source observation, when active work has no remaining capacity.
        node.accept_file_consent_event(&request, &target).unwrap();
    }));
    {
        let mut scan = node.group_file_delivery.scan.lock().unwrap();
        scan.cursor = None;
        scan.source = None;
        scan.repair_after = None;
    }
    node.refill_group_file_delivery().unwrap();
    assert!(injected.load(Ordering::SeqCst));
    {
        let scan = node.group_file_delivery.scan.lock().unwrap();
        assert!(
            scan.rescan_requested && scan.repair_after.is_none(),
            "the older EOF cannot overwrite the full-queue receiver request"
        );
    }
    *node.account_client_test_hook.lock().unwrap() = None;
    // Use a synthetic full-queue entry with no durable offer. A late HAVE
    // must leave it for revalidation and cannot publish success.
    let (victim, missing) = queue
        .lock()
        .unwrap()
        .iter()
        .find(|(_, job)| job.manifest != fixture.manifest)
        .map(|(key, job)| (*key, job.clone()))
        .unwrap();
    let before = generation();
    assert!(!node.settle_group_file_dispatch(&victim, &missing).unwrap());
    assert_eq!(generation(), before);
    assert!(queue.lock().unwrap().remove(&victim).is_some());
    // The signed request changes the authorization source. Its bounded
    // preparation can require several turns for whichever recipient the
    // randomized identities placed first; one turn is not an admission promise.
    for _ in 0..1024 {
        match node.refill_group_file_delivery() {
            Ok(()) | Err(LogError::StaleCursor) => {}
            Err(error) => panic!("group refill failed: {error}"),
        }
        if node
            .group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .contains_key(&key)
        {
            break;
        }
    }
    let mut jobs = queue.lock().unwrap();
    assert_eq!(
        jobs[&key].demand,
        Some(requested_id),
        "releasing one bounded slot must admit the retained current request"
    );
    assert!(jobs.len() <= MAX_GROUP_FILE_JOBS);
    // Leave one pending recipient for this manifest alongside unrelated jobs.
    jobs.retain(|candidate, _| candidate.0 != fixture.manifest || *candidate == key);
    drop(jobs);
    let before = generation();
    assert!(node.settle_group_file_dispatch(&key, &job).unwrap());
    assert_eq!(generation(), before);
    let current = queue.lock().unwrap()[&key].clone();
    assert_eq!(
        current.demand,
        Some(requested_id),
        "a repeated completion cannot retire a newer signed request"
    );
    assert!(node.settle_group_file_dispatch(&key, &current).unwrap());
    assert!(!node.group_custody_pending(fixture.manifest));
    assert_eq!(
        generation(),
        before.wrapping_add(1),
        "acceptance and final retirement share a wake"
    );
    queue.lock().unwrap().insert(key, current.clone());
    assert!(node.settle_group_file_dispatch(&key, &current).unwrap());
    assert!(!node.group_custody_pending(fixture.manifest));
    assert_eq!(
        generation(),
        before.wrapping_add(2),
        "retiring the last pending recipient changes the card"
    );
    assert!(node.settle_group_file_dispatch(&key, &current).unwrap());
    assert_eq!(
        generation(),
        before.wrapping_add(2),
        "already retired and unchanged"
    );
}

#[tokio::test]
async fn group_file_publisher_leaves_incoming_mailbox_to_dedicated_drain() {
    use super::super::opaque_relay::incremental::RECEIVE_ENTRY_CALLS;
    use crate::eventlog::sync::network::NetworkSyncStore;
    use crate::postoffice::{IndexedPostOffice, federation::IndexedRelayEndpoint};
    use crate::storage::profile::ProfileStorageLease;
    let fixture = queued_fixture_with_size(crate::file::CHUNK_SIZE * 2 + 1).await;
    let node = &fixture.node;
    node.refill_group_file_delivery().unwrap();
    let (key, job) = {
        let mut jobs = node.group_file_delivery.jobs.lock().unwrap();
        for job in jobs.values_mut() {
            job.retry_after =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
        }
        let (key, job) = jobs.iter_mut().next().unwrap();
        job.retry_after = None;
        (*key, job.clone())
    };
    assert!(settle_job(node, &job));
    let recipient = fixture
        .peers
        .iter()
        .find(|peer| peer.public() == job.recipient)
        .unwrap();
    let proof = node.historical_author(&job.recipient.ed25519_pub).unwrap();
    let relay = DeviceIdentity::generate();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let announce = Announce::new_post_office_with_account(
        &relay,
        &crate::identity::account::Account::generate(),
        "Publish relay",
        listener.local_addr().unwrap().port(),
    );
    assert!(announce.valid_presence());
    node.roster
        .lock()
        .unwrap()
        .update(&announce, "127.0.0.1".parse().unwrap(), &node.user_id());
    let relay_root = tempfile::tempdir().unwrap();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_root.path()).unwrap(),
        &relay_root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let relay_public = relay.public();
    let mailbox = RelayMailbox::new(&node.identity, &job.recipient, &relay_public).unwrap();
    let historical = node.log.lock().unwrap().events(&fixture.channel).unwrap();
    let mut seeded = 0;
    let mut pending_outer = None;
    for event in historical
        .iter()
        .filter(|event| event.kind == EventKind::Message)
        .take(8)
    {
        let outer = mailbox.wrap(event).unwrap();
        office.ingest(outer.clone()).unwrap();
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .remember(mailbox.id(), &[(outer.id, event.id)]);
        pending_outer.get_or_insert(outer.id);
        seeded += 1;
    }
    assert_eq!(seeded, 8);
    let (old_receipt_key, old_receipt_bytes) = node.seed_duplex_receipt_pending_for_test(
        &relay.public(),
        &job.recipient,
        fixture.file,
        pending_outer.unwrap(),
    );
    let chunks = node
        .files
        .lock()
        .unwrap()
        .retention_for(fixture.file)
        .unwrap()
        .unwrap()
        .chunks;
    let final_chunk = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .authored_header(
            &fixture.file,
            Author::from_ed25519(node.identity.public().ed25519_pub),
            u64::from(chunks),
        )
        .unwrap()
        .unwrap()
        .id;
    let final_event = node.log.lock().unwrap().get(&final_chunk).unwrap().unwrap();
    let final_outer = mailbox.wrap(&final_event).unwrap().id;
    assert!(
        chunks > 1,
        "redispatch must exercise more than its final chunk"
    );
    let chunk_outers: Vec<_> = node
        .log
        .lock()
        .unwrap()
        .events(&fixture.file)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == EventKind::Message)
        .map(|event| mailbox.wrap(&event).unwrap().id)
        .collect();
    assert_eq!(chunk_outers.len(), chunks as usize);
    let relay_store = Arc::new(Mutex::new(office.clone()));
    let served_store = relay_store.clone();
    let replacement_root = tempfile::tempdir().unwrap();
    let (reset_server, mut reset_requests) =
        tokio::sync::mpsc::unbounded_channel::<tokio::sync::oneshot::Sender<()>>();
    let server = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = accepted.unwrap();
                    let endpoint = IndexedRelayEndpoint::new(served_store.lock().unwrap().clone(), None, None);
                    let relay = DeviceIdentity::from_secret_bytes(relay.secret_bytes().0, relay.secret_bytes().1);
                    let announce = announce.clone();
                    connections.spawn(async move {
                        let channel = crate::transport::SecureChannel::accept_with_presence(
                            stream, &relay, Some(&announce), |_| true,
                        ).await.unwrap();
                        endpoint.serve_connection_checked(channel, None).await.unwrap();
                    });
                }
                result = connections.join_next(), if !connections.is_empty() => {
                    result.unwrap().unwrap();
                }
                reset = reset_requests.recv() => {
                    let completed = reset.expect("reset owner closed before server retirement");
                    connections.shutdown().await;
                    let _ = completed.send(());
                }
            }
        }
    });
    let result = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        node.storage.database().transaction(|c| {
            c.execute_batch("CREATE TEMP TRIGGER fail_custody_dispatch BEFORE INSERT ON file_book_custody_dispatch BEGIN SELECT RAISE(ABORT,'injected dispatch failure'); END")?;
            Ok(())
        }).unwrap();
        let progress = node.subscribe_file_changes();
        RECEIVE_ENTRY_CALLS.with(|calls| calls.set(0));
        node.retry_group_file_delivery().await;
        assert!(!progress.has_changed().unwrap(), "failed settlement must not announce progress");
        assert!(office.durable_have(&mailbox.id(), &final_outer).unwrap(),
            "the failure cut is after actual durable relay acceptance");
        assert!(node.group_file_delivery.jobs.lock().unwrap().contains_key(&key),
            "failed scheduling persistence must retain the real dispatch for retry");
        assert!(!node.files.lock().unwrap().attachment_custody_settled(
            fixture.file, fixture.manifest, &job.recipient, None).unwrap());
        node.storage.database().transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_custody_dispatch")?;
            Ok(())
        }).unwrap();
        node.group_file_delivery.jobs.lock().unwrap().get_mut(&key).unwrap().retry_after = None;
        node.retry_group_file_delivery().await;
        assert!(progress.has_changed().unwrap(), "successful retry must announce durable acceptance");
        let publisher_reads = RECEIVE_ENTRY_CALLS.with(std::cell::Cell::get);
        let held_before_approval = office.durable_have(&mailbox.id(), &final_outer).unwrap();
        assert!(
            held_before_approval,
            "the real relay must first hold the final chunk"
        );
        assert!(
            !node.group_file_delivery.jobs.lock().unwrap().contains_key(&key),
            "durably accepted group custody must leave the active dispatch queue instead of periodically replenishing a bounded relay"
        );
        node.queue_group_file_delivery(fixture.file, fixture.manifest).unwrap();
        assert!(
            !node.group_file_delivery.jobs.lock().unwrap().contains_key(&key),
            "historical refill must preserve settled dispatch across heavy runtime owner eviction"
        );
        node.retry_group_file_delivery().await;
        assert!(
            !node.group_file_delivery.jobs.lock().unwrap().contains_key(&key),
            "an unrelated wake must not recreate a completed dispatch"
        );
        let preserved_receipt = node
            .opaque_receive_cache
            .lock()
            .unwrap()
            .get_checkpoint(&old_receipt_key)
            .unwrap()
            == Some(old_receipt_bytes.clone());
        // Replace the real relay store under the same authenticated endpoint.
        // Closing its existing sockets ensures the next exchange reaches that
        // replacement instead of an old pooled connection's retained store.
        office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(replacement_root.path()).unwrap(),
            &replacement_root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        *relay_store.lock().unwrap() = office.clone();
        let (reset_done, reset_finished) = tokio::sync::oneshot::channel();
        reset_server.send(reset_done).unwrap();
        reset_finished.await.unwrap();
        assert!(!office.durable_have(&mailbox.id(), &final_outer).unwrap());
        node.queue_group_file_delivery(fixture.file, fixture.manifest).unwrap();
        node.retry_group_file_delivery().await;
        assert!(!office.durable_have(&mailbox.id(), &final_outer).unwrap(),
            "loss of a bounded relay cache must not by itself resurrect historical file deposits");
        let preserved_after_reset = node.opaque_receive_cache.lock().unwrap()
            .get_checkpoint(&old_receipt_key).unwrap() == Some(old_receipt_bytes.clone());
        // A genuine signed receiver request travels through the relay, even
        // when the source and recipient cannot make a direct connection.
        let requested = Decision {
            file: fixture.file,
            manifest: fixture.manifest,
            sender: node.identity.public(),
            recipient: job.recipient.clone(),
            sender_account: Some(node.account_id()),
            recipient_account: proof.account_id().unwrap(),
            decision: ReceiveDecision::Accepted,
            completion: None,
        }.event(recipient, 1).unwrap();
        office.ingest(mailbox.wrap(&requested).unwrap()).unwrap();
        // The replacement deliberately closed pooled sockets. Authenticate a
        // fresh receive exchange so this demand test does not consume the
        // separate failed-drain cooldown while probing an old pooled socket.
        let relay_addr = node.roster.lock().unwrap().get(&relay_public.user_id()).unwrap().addr;
        let mut receiving = node.privacy_dial(relay_addr, &relay_public).await.unwrap();
        node.opaque_relay_round(&mut receiving, &job.recipient, None).await.unwrap();
        node.recycle_sync_channel(receiving);
        assert_eq!(node.group_file_custody_consent(fixture.file, fixture.manifest, &job.recipient).unwrap(),
            CustodyConsent::Requested(requested.id), "the real receive exchange must import the signed demand");
        let superseding_request = Decision::open(&requested).unwrap().event(recipient, 2).unwrap();
        let changed_demand = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let changed = changed_demand.clone();
        let latest = superseding_request.clone();
        let target = job.recipient.clone();
        let weak = Arc::downgrade(node);
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, stage| {
            if stage == "group_file_dispatch_before_settle" && peer == target
                && !changed.swap(true, Ordering::SeqCst)
            {
                weak.upgrade().unwrap().accept_file_consent_event(&latest, &peer).unwrap();
            }
        }));
        RECEIVE_ENTRY_CALLS.with(|calls| calls.set(0));
        // The imported signed demand invalidates the prior finite source view.
        // Drive its preparation owner until the actual network completion cut,
        // rather than assuming every randomized recipient is warm in one turn.
        for _ in 0..128 {
            if let Some(pending) = node.group_file_delivery.jobs.lock().unwrap().get_mut(&key) {
                pending.retry_after = None;
            }
            node.retry_group_file_delivery().await;
            if changed_demand.load(Ordering::SeqCst) { break; }
        }
        assert!(changed_demand.load(Ordering::SeqCst), "the real completion race cut must run");
        for outer in &chunk_outers {
            assert!(office.durable_have(&mailbox.id(), outer).unwrap(),
                "a genuine request must redispatch every signed file chunk");
        }
        assert!(node.files.lock().unwrap().attachment_custody_settled(
            fixture.file, fixture.manifest, &job.recipient, Some(requested.id)).unwrap());
        assert!(!node.files.lock().unwrap().attachment_custody_settled(
            fixture.file, fixture.manifest, &job.recipient, Some(superseding_request.id)).unwrap(),
            "an old completed upload cannot settle a request committed after its captured demand");
        assert_eq!(node.group_file_delivery.jobs.lock().unwrap()[&key].demand,
            Some(superseding_request.id), "new demand must survive the old job's retirement");
        *node.account_client_test_hook.lock().unwrap() = None;
        for _ in 0..128 {
            if let Some(pending) = node.group_file_delivery.jobs.lock().unwrap().get_mut(&key) {
                pending.retry_after = None;
            }
            node.retry_group_file_delivery().await;
            if !node.group_file_delivery.jobs.lock().unwrap().contains_key(&key) { break; }
        }
        let replacement_reads = RECEIVE_ENTRY_CALLS.with(std::cell::Cell::get);
        let restored_custody = office.durable_have(&mailbox.id(), &final_outer).unwrap();
        assert!(!node.group_file_delivery.jobs.lock().unwrap().contains_key(&key),
            "the requested redeposit must itself settle after actual durable HAVE");
        node.accept_file_consent_event(&superseding_request, &job.recipient).unwrap();
        node.queue_group_file_delivery(fixture.file, fixture.manifest).unwrap();
        assert!(!node.group_file_delivery.jobs.lock().unwrap().contains_key(&key),
            "replaying the same receiver request cannot reopen its settled dispatch");
        // Exercise the generic immediate group publisher through its owning
        // consumer too, with unrelated incoming work in the same peer mailbox.
        let mut generic_pending = None;
        for event in historical
            .iter()
            .filter(|event| event.kind == EventKind::Message)
            .take(8)
        {
            let outer = mailbox.wrap(event).unwrap();
            office.ingest(outer.clone()).unwrap();
            generic_pending.get_or_insert(outer.id);
        }
        let (generic_receipt_key, generic_receipt_bytes) = node
            .seed_duplex_receipt_pending_for_test(
                &relay_public,
                &job.recipient,
                fixture.channel,
                generic_pending.unwrap(),
            );
        let manifest_event = node
            .log
            .lock()
            .unwrap()
            .get(&fixture.manifest)
            .unwrap()
            .unwrap();
        let manifest_outer = mailbox.wrap(&manifest_event).unwrap().id;
        assert!(!office.durable_have(&mailbox.id(), &manifest_outer).unwrap());
        RECEIVE_ENTRY_CALLS.with(|calls| calls.set(0));
        let generic_confirmed = node
            .replicate_to_post_office_targets_confirming(
                fixture.channel,
                vec![job.recipient.clone()],
                Some(fixture.manifest),
            )
            .await
            .unwrap();
        let generic_reads = RECEIVE_ENTRY_CALLS.with(std::cell::Cell::get);
        let generic_held =
            generic_confirmed && office.durable_have(&mailbox.id(), &manifest_outer).unwrap();
        let generic_preserved = node
            .opaque_receive_cache
            .lock()
            .unwrap()
            .get_checkpoint(&generic_receipt_key)
            .unwrap()
            == Some(generic_receipt_bytes);
        let declined = Decision {
            file: fixture.file,
            manifest: fixture.manifest,
            sender: node.identity.public(),
            recipient: job.recipient.clone(),
            sender_account: Some(node.account_id()),
            recipient_account: proof.account_id().unwrap(),
            decision: ReceiveDecision::Declined,
            completion: None,
        }
        .event(recipient, 3)
        .unwrap();
        office.ingest(mailbox.wrap(&declined).unwrap()).unwrap();
        RECEIVE_ENTRY_CALLS.with(|calls| calls.set(0));
        node.drain_from_post_office().await;
        let drain_reads = RECEIVE_ENTRY_CALLS.with(std::cell::Cell::get);
        let refused = !settle_job(node, &job);
        if let Some(job) = node.group_file_delivery.jobs.lock().unwrap().get_mut(&key) {
            job.retry_after = None;
        }
        node.retry_group_file_delivery().await;
        let retired = !node
            .group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .contains_key(&key);
        (
            publisher_reads,
            held_before_approval,
            drain_reads,
            refused,
            retired,
            preserved_receipt,
            replacement_reads,
            restored_custody,
            preserved_after_reset,
            generic_reads,
            generic_held,
            generic_preserved,
        )
    })
    .await;
    server.abort();
    let _ = server.await;
    let (
        publisher_reads,
        held,
        drain_reads,
        refused,
        retired,
        preserved_receipt,
        replacement_reads,
        restored_custody,
        preserved_after_reset,
        generic_reads,
        generic_held,
        generic_preserved,
    ) = result.unwrap();
    assert!(
        held,
        "publication must obtain real final-chunk custody before approval"
    );
    assert!(
        drain_reads > 0,
        "the dedicated drain must still own real incoming work"
    );
    assert!(
        refused && retired,
        "a refusal imported by the drain must revoke and retire the outgoing job"
    );
    assert_eq!(
        publisher_reads, 0,
        "outgoing group-file custody scanned {publisher_reads} unrelated incoming mailbox IDs"
    );
    assert!(
        preserved_receipt,
        "publishing must preserve the old duplex Some(file) receipt byte for byte, including pending work and all receive bindings"
    );
    assert_eq!(
        replacement_reads, 0,
        "remote store replacement must not turn publication into incoming work"
    );
    assert!(
        restored_custody,
        "a fresh receiver request must restore actual final-chunk custody; the old dispatch record is not current custody"
    );
    assert!(
        preserved_after_reset,
        "remote replacement must preserve the original duplex receipt byte for byte"
    );
    assert!(
        generic_held,
        "generic publication must establish actual requested-manifest custody"
    );
    assert_eq!(
        generic_reads, 0,
        "generic immediate publication scanned {generic_reads} unrelated incoming mailbox IDs"
    );
    assert!(
        generic_preserved,
        "generic publication must preserve its old duplex Some(group) receipt byte for byte"
    );
}

#[tokio::test]
async fn group_file_queue_restarts_skip_queued_prefix_and_admit_all_five_recipients() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let file = fixture.file;
    let manifest = fixture.manifest;
    let before = node.received_files.lock().unwrap().body_reads();
    let projections = node.channel_checkpoints.projection_hydrations();
    let event_bodies = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .body_read_counts();
    node.queue_group_file_delivery(file, manifest).unwrap();
    assert_eq!(
        node.channel_checkpoints.projection_hydrations(),
        projections
    );
    assert_eq!(
        node.log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts(),
        event_bodies
    );
    assert_eq!(
        node.received_files.lock().unwrap().body_reads(),
        before,
        "queued keys are revalidated by the retry owner, not rehydrated by every refill"
    );
}

fn settle_job(node: &Node, job: &GroupFileUpload) -> bool {
    for _ in 0..4096 {
        match node.group_file_custody_allowed(job) {
            Ok(allowed) => return allowed,
            Err(LogError::StaleCursor) => {}
            Err(error) => panic!("queued custody preparation failed: {error}"),
        }
    }
    panic!("queued custody did not finish finite preparation")
}

#[tokio::test]
async fn group_file_five_queued_warm_jobs_compare_versions_without_sql_changes() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let jobs: Vec<_> = node
        .group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .values()
        .cloned()
        .collect();
    // Establish all five exact authorizations. A four-view LRU alone cannot
    // retain them, so the following cycles exercise real eviction pressure.
    for job in &jobs {
        assert!(settle_job(node, job));
    }
    let before = node
        .storage
        .database()
        .read(|c| Ok(c.total_changes()))
        .unwrap();
    for _ in 0..2 {
        // Real retry selection clones jobs afresh, rather than borrowing the
        // original queue entry or depending on one call's stack-local result.
        let selected: Vec<_> = node
            .group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect();
        for job in &selected {
            assert!(settle_job(node, job));
        }
    }
    assert_eq!(
        node.storage
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap(),
        before,
        "five unchanged queued scopes must compare qualified versions without rebuilding SQL selections"
    );
}

#[tokio::test]
async fn group_file_queued_qualification_rechecks_appends_and_signed_departure() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let jobs: Vec<_> = node
        .group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .values()
        .cloned()
        .collect();
    for job in &jobs {
        assert!(settle_job(node, job));
    }
    let job = {
        let views = node.group_file_delivery.authorization.lock().unwrap();
        jobs.iter()
            .find(|job| {
                !views.contains_key(&(
                    *fixture.channel.as_bytes(),
                    job.recipient.ed25519_pub,
                    job.recipient.x25519_pub,
                ))
            })
            .unwrap()
            .clone()
    };
    let before_stamp = node
        .sync_store(&job.recipient)
        .lock()
        .unwrap()
        .history_sync_stamp(&fixture.channel)
        .unwrap();
    assert!(before_stamp.is_some());
    append_history(node, fixture.channel, 1);
    crate::node::test_support::settle_group_metadata(node, fixture.channel);
    let after_stamp = node
        .sync_store(&job.recipient)
        .lock()
        .unwrap()
        .history_sync_stamp(&fixture.channel)
        .unwrap();
    assert_ne!(
        before_stamp, after_stamp,
        "ordinary source append changes the qualified observation"
    );
    let before = node
        .storage
        .database()
        .read(|c| Ok(c.total_changes()))
        .unwrap();
    assert!(
        settle_job(node, &job),
        "the retained manifest remains authorized after a new message"
    );
    assert!(
        node.storage
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap()
            > before,
        "an evicted scope must requalify through its exact prepared owner after a source version change"
    );
    let warm = node
        .storage
        .database()
        .read(|c| Ok(c.total_changes()))
        .unwrap();
    assert!(settle_job(node, &job));
    assert_eq!(
        node.storage
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap(),
        warm
    );
    let peer = fixture
        .peers
        .iter()
        .find(|peer| peer.public() == job.recipient)
        .unwrap();
    let leave = {
        let log = node.log.lock().unwrap();
        let (parents, lamport) = log.prepare(&fixture.channel).unwrap();
        Event::new(
            peer,
            fixture.channel,
            1,
            parents,
            lamport,
            1,
            EventKind::ChannelLeave,
            vec![],
        )
    };
    node.log.lock().unwrap().append(leave).unwrap();
    assert!(
        !matches!(node.group_file_custody_allowed(&job), Ok(true)),
        "a queued positive qualification must not conceal an unapplied signed departure"
    );
    crate::node::test_support::settle_group_metadata(node, fixture.channel);
    assert!(
        !settle_job(node, &job),
        "fresh membership still governs every use of a qualified job"
    );
}

#[tokio::test]
async fn group_file_offer_reads_one_visible_membership_state() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    crate::node::test_support::settle_group_metadata(node, fixture.channel);
    let peer = fixture.peers.first().unwrap().public();
    let before = node.channel_checkpoints.state_hydrations();
    assert!(
        node.group_file_offer(fixture.file, fixture.manifest, &peer)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        node.channel_checkpoints.state_hydrations() - before,
        1,
        "group file visibility and membership decoded the same checkpoint twice"
    );
}

#[tokio::test]
async fn group_file_refused_and_completed_cold_recipients_skip_outgoing_preparation() {
    for completed in [false, true] {
        let fixture = queued_fixture().await;
        let node = &fixture.node;
        let completion = if completed {
            let chunks = node
                .files
                .lock()
                .unwrap()
                .retention_for(fixture.file)
                .unwrap()
                .unwrap()
                .chunks;
            Some(
                node.log
                    .lock()
                    .unwrap()
                    .repository()
                    .unwrap()
                    .authored_header(
                        &fixture.file,
                        Author::from_ed25519(node.identity.public().ed25519_pub),
                        u64::from(chunks),
                    )
                    .unwrap()
                    .expect("verified source has its exact final chunk")
                    .id,
            )
        } else {
            None
        };
        for peer in &fixture.peers {
            let proof = node.historical_author(&peer.public().ed25519_pub).unwrap();
            let decision = Decision {
                file: fixture.file,
                manifest: fixture.manifest,
                sender: node.identity.public(),
                recipient: peer.public(),
                sender_account: Some(node.account_id()),
                recipient_account: proof.account_id().unwrap(),
                decision: if completed {
                    ReceiveDecision::Accepted
                } else {
                    ReceiveDecision::Declined
                },
                completion,
            };
            let event = decision.event(peer, 1).unwrap();
            assert!(
                Decision::open(&event).is_some_and(|opened| opened == decision),
                "fixture must first verify the original recipient's signed terminal control"
            );
            assert!(
                node.accept_file_consent_event(&event, &peer.public())
                    .unwrap()
            );
            let retained = node
                .file_consent
                .lock()
                .unwrap()
                .received_control_for(fixture.manifest, &peer.public())
                .unwrap()
                .expect("the authenticated exact control must be durably retained");
            assert_eq!(retained.id, event.id);
            assert!(Decision::open(&retained).is_some_and(|opened| opened == decision));
            let projections = node.channel_checkpoints.projection_hydrations();
            let states = node.channel_checkpoints.state_hydrations();
            let changes = || {
                node.storage
                    .database()
                    .read(|c| Ok(c.total_changes()))
                    .unwrap()
            };
            let before = changes();
            assert!(
                node.accept_file_consent_event(&event, &peer.public())
                    .unwrap()
            );
            assert_eq!(changes(), before, "a duplicate must not publish any rows");
            assert_eq!(
                (
                    node.channel_checkpoints.projection_hydrations() - projections,
                    node.channel_checkpoints.state_hydrations() - states
                ),
                (0, 0),
                "a signed relay replay cannot change this recipient's durable choice"
            );
        }
        // Simulate reconstruction after process-local jobs and selections were
        // discarded. Signed terminal controls remain in their durable owner.
        crate::node::test_support::settle_group_metadata(node, fixture.channel);
        let receipts = node
            .group_attachment_receipts(fixture.file, fixture.manifest, None)
            .unwrap();
        assert_eq!(receipts.entries.len(), fixture.peers.len());
        assert!(receipts.next.is_none());
        for peer in &fixture.peers {
            let receipt = receipts
                .entries
                .iter()
                .find(|receipt| receipt.device_id == peer.public().user_id())
                .unwrap();
            assert_eq!(receipt.completed, completed);
            assert_eq!(
                receipt.decision,
                if completed {
                    ReceiveDecision::Accepted
                } else {
                    ReceiveDecision::Declined
                }
            );
        }
        assert!(
            node.group_attachment_receipts(fixture.channel, fixture.manifest, None)
                .unwrap()
                .entries
                .is_empty()
        );
        for peer in &fixture.peers {
            assert!(
                node.group_file_offer(fixture.file, fixture.manifest, &peer.public())
                    .unwrap()
                    .is_some(),
                "fixture must retain a currently authorized signed offer"
            );
        }
        let progress = node.file_progress(fixture.file).unwrap().unwrap();
        assert_eq!(progress.done, progress.total);
        let changes = node.subscribe_file_changes();
        let initial = *changes.borrow();
        assert!(node.group_custody_pending(fixture.manifest));
        for _ in 0..fixture.peers.len() {
            node.retry_group_file_delivery().await;
            if !node.group_custody_pending(fixture.manifest) {
                break;
            }
        }
        assert!(!node.group_custody_pending(fixture.manifest));
        assert_eq!(
            *changes.borrow(),
            initial.wrapping_add(1),
            "only the final closed recipient clears the pending card"
        );
        node.group_file_delivery
            .authorization
            .lock()
            .unwrap()
            .clear();
        let before = node
            .storage
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap();
        crate::node::file_consent::signature_observations::reset();
        let batches = || node.file_consent.lock().unwrap().admission_batches.get();
        let initial = batches();
        for pass in 1..=2 {
            node.queue_group_file_delivery(fixture.file, fixture.manifest)
                .expect(
                    "definitive signed terminal decisions must bypass cold entitlement preparation",
                );
            assert_eq!(
                batches() - initial,
                pass,
                "five terminal recipients share one fresh publication check per pass"
            );
            assert!(node.group_file_delivery.jobs.lock().unwrap().is_empty());
            assert!(
                node.group_file_delivery
                    .authorization
                    .lock()
                    .unwrap()
                    .is_empty(),
                "terminal recipients must not recreate source-history selections"
            );
        }
        assert_eq!(
            crate::node::file_consent::signature_observations::count(),
            0,
            "warm terminal controls must reuse the store's authenticated decision instead of verifying it again"
        );
        assert_eq!(
            node.storage
                .database()
                .read(|c| Ok(c.total_changes()))
                .unwrap(),
            before,
            "five terminal recipients must remain read-only after restart (completed={completed})"
        );
    }
}

#[tokio::test]
async fn group_file_no_relay_retries_cool_all_five_jobs_without_repeated_reads() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    for _ in 0..3 {
        node.retry_group_file_delivery().await;
    }
    assert!(
        node.group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .values()
            .all(|job| job.retry_after.is_some()),
        "every recipient must get a fair attempt and a deadline even without an eligible relay"
    );
    for job in node.group_file_delivery.jobs.lock().unwrap().values_mut() {
        job.retry_after = Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
    }
    assert!(
        !node.group_file_work_pending(),
        "cooled jobs must permit idle cadence"
    );
    let before = node.received_files.lock().unwrap().body_reads();
    let sql = node
        .storage
        .database()
        .read(|c| Ok(c.total_changes()))
        .unwrap();
    node.retry_group_file_delivery().await;
    assert_eq!(
        node.received_files.lock().unwrap().body_reads(),
        before,
        "cooled retries and stable EOF must not hydrate retained offers"
    );
    assert_eq!(
        node.storage
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap(),
        sql
    );
    node.group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .values_mut()
        .next()
        .unwrap()
        .retry_after = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    assert!(
        node.group_file_work_pending(),
        "expired work must become eligible again"
    );
    node.retry_group_file_delivery().await;
    assert!(!node.group_file_work_pending());
}

#[tokio::test]
async fn group_file_admission_reads_one_signed_decision_per_new_recipient() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let recipient = node
        .group_file_delivery
        .authorization
        .lock()
        .unwrap()
        .keys()
        .find(|(channel, _, _)| *channel == *fixture.channel.as_bytes())
        .expect("warm recipient scope")
        .1;
    let key = (fixture.manifest, recipient);
    assert!(
        node.group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .remove(&key)
            .is_some()
    );
    let reads = || {
        node.file_consent
            .lock()
            .unwrap()
            .decision_snapshot_reads
            .get()
    };
    let before = reads();
    node.queue_group_file_delivery(fixture.file, fixture.manifest)
        .unwrap();
    assert!(
        node.group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .contains_key(&key)
    );
    assert_eq!(reads() - before, 1);
}

#[test]
fn group_file_discovery_distinguishes_early_restarts_from_due_repairs() {
    use crate::storage::work_summary::GroupPageReason as Reason;
    let input = ([0; 32], false, 1, 2);
    let source = (3, 4);
    let mut scan = GroupFileScan::default();
    assert_eq!(scan.page_reason(input, source), Reason::First);
    scan.source = Some(source);
    scan.input = Some(input);
    assert_eq!(scan.page_reason(input, source), Reason::Retry);
    scan.cursor = Some(7);
    assert_eq!(scan.page_reason(input, (4, 4)), Reason::Resume);
    assert_eq!(scan.page_reason(input, (4, 5)), Reason::Transcript);
    scan.cursor = None;
    scan.repair_after = Some(std::time::Instant::now());
    assert_eq!(scan.page_reason(input, source), Reason::Repair);
    assert_eq!(scan.page_reason(input, (4, 4)), Reason::Transcript);
    for (changed, expected) in [
        (([1; 32], false, 1, 2), Reason::Authority),
        (([0; 32], true, 1, 2), Reason::Sharing),
        (([0; 32], false, 1, 3), Reason::Policy),
        (([1; 32], false, 2, 3), Reason::Files),
    ] {
        assert_eq!(scan.page_reason(changed, source), expected);
    }
    scan.rescan_requested = true;
    assert_eq!(scan.page_reason(input, source), Reason::Overflow);
}

#[tokio::test]
async fn group_file_stable_refill_eof_skips_unchanged_rows() {
    use crate::node::transcript_repository::take_header_reads_for_test as take_reads;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    node.refill_group_file_delivery().unwrap();
    take_reads();
    node.refill_group_file_delivery().unwrap();
    assert_eq!(
        take_reads(),
        0,
        "unchanged EOF must sleep until its repair deadline or source revision changes"
    );
    let progress = node.subscribe_file_changes();
    let group = node.group_file_changes.subscribe();
    node.note_file_progress_change();
    assert!(progress.has_changed().unwrap());
    assert!(!group.has_changed().unwrap());
    node.refill_group_file_delivery().unwrap();
    assert_eq!(take_reads(), 0);
    let event = Event::new(
        &node.identity,
        ConversationId::new([197; 32]),
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![1],
    );
    node.log.lock().unwrap().append_durable(event).unwrap();
    node.refill_group_file_delivery().unwrap();
    assert_eq!(
        take_reads(),
        0,
        "an unrelated message append must preserve completed discovery"
    );
    {
        let mut scan = node.group_file_delivery.scan.lock().unwrap();
        scan.repair_after = scan
            .repair_after
            .map(|at| at - std::time::Duration::from_secs(61));
    }
    node.refill_group_file_delivery().unwrap();
    assert_eq!(
        take_reads(),
        0,
        "an unrelated wake after 61 seconds must not rediscover unchanged historical offers"
    );
    node.group_file_delivery.scan.lock().unwrap().repair_after =
        Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    node.refill_group_file_delivery().unwrap();
    assert!(
        take_reads() > 0,
        "periodic repair revisits eligibility without FILES appends"
    );
    take_reads();
    node.received_files
        .lock()
        .unwrap()
        .record_durable(&unrelated_file_row(217))
        .unwrap();
    node.refill_group_file_delivery().unwrap();
    assert!(
        take_reads() > 0,
        "FILES append immediately reopens discovery"
    );
}

#[tokio::test]
async fn group_file_quiet_discovery_reopens_for_semantics_and_exact_request() {
    use crate::node::transcript_repository::take_header_reads_for_test as take_reads;
    use crate::storage::database::observations::READ_GUARDS;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    node.refill_group_file_delivery().unwrap();
    take_reads();
    let reads = READ_GUARDS.get();
    node.group_file_authority_revision().unwrap();
    let authority_reads = READ_GUARDS.get() - reads;
    let reads = READ_GUARDS.get();
    let input = node.group_file_discovery_input().unwrap();
    assert_eq!(
        READ_GUARDS.get() - reads,
        authority_reads,
        "unexpected consent read during discovery"
    );
    node.attachment_consent
        .lock()
        .unwrap()
        .decide(EventId::new([191; 32]), false)
        .unwrap();
    assert_eq!(node.group_file_discovery_input().unwrap(), input);
    node.refill_group_file_delivery().unwrap();
    assert_eq!(
        take_reads(),
        0,
        "an unrelated incoming decision reopened authored history"
    );
    node.set_network_cost(super::super::network_cost::NetworkCost::Restricted);
    node.refill_group_file_delivery().unwrap();
    assert!(
        take_reads() > 0,
        "sharing changes reopen discovery before sparse repair"
    );
    take_reads();
    node.set_attachment_global_auto(!node.attachment_global_auto().unwrap())
        .unwrap();
    node.refill_group_file_delivery().unwrap();
    assert!(
        take_reads() > 0,
        "committed attachment policy changes reopen discovery"
    );
    take_reads();
    node.set_channel_announcement_if(
        fixture.channel,
        Some("new signed metadata"),
        None,
        |commit| commit(),
    )
    .await
    .unwrap();
    node.refill_group_file_delivery().unwrap();
    assert!(take_reads() > 0, "signed group metadata reopens discovery");
    let (key, job) = node
        .group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .iter()
        .next()
        .map(|(key, job)| (*key, job.clone()))
        .unwrap();
    let recipient = fixture
        .peers
        .iter()
        .find(|peer| peer.public() == job.recipient)
        .unwrap();
    let proof = node.historical_author(&job.recipient.ed25519_pub).unwrap();
    let request = Decision {
        file: fixture.file,
        manifest: fixture.manifest,
        sender: node.identity.public(),
        recipient: job.recipient.clone(),
        sender_account: Some(node.account_id()),
        recipient_account: proof.account_id().unwrap(),
        decision: ReceiveDecision::Accepted,
        completion: None,
    }
    .event(recipient, 1)
    .unwrap();
    node.group_file_delivery.jobs.lock().unwrap().remove(&key);
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .repair_after
            .is_some()
    );
    let before = *node.file_changes.borrow();
    assert!(
        node.accept_file_consent_event(&request, &job.recipient)
            .unwrap()
    );
    assert_eq!(
        node.group_file_delivery.jobs.lock().unwrap()[&key].demand,
        Some(request.id),
        "authenticated exact demand enters immediately despite quiet discovery"
    );
    assert_ne!(*node.file_changes.borrow(), before, "publish file progress");
    take_reads();
    node.refill_group_file_delivery().unwrap();
    assert_eq!(
        take_reads(),
        0,
        "an admitted request must not reopen discovery"
    );
    assert_eq!(
        node.group_file_delivery.jobs.lock().unwrap()[&key].demand,
        Some(request.id)
    );
}

#[tokio::test]
async fn group_file_discovery_does_not_acknowledge_a_concurrent_semantic_change() {
    use crate::node::transcript_repository::take_header_reads_for_test as take_reads;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let weak = Arc::downgrade(node);
    *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, stage| {
        if stage == "group_file_refill_before_publish" {
            weak.upgrade()
                .unwrap()
                .set_network_cost(super::super::network_cost::NetworkCost::Restricted);
        }
    }));
    node.refill_group_file_delivery().unwrap();
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .repair_after
            .is_none(),
        "an older EOF cannot acknowledge a sharing change during discovery"
    );
    *node.account_client_test_hook.lock().unwrap() = None;
    take_reads();
    node.refill_group_file_delivery().unwrap();
    assert!(take_reads() > 0);
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .repair_after
            .is_some()
    );
}

#[tokio::test]
async fn group_file_full_queue_retains_scan_backlog_and_independent_retry_progress() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let original_keys: Vec<_> = node
        .group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .keys()
        .copied()
        .collect();
    {
        let mut jobs = node.group_file_delivery.jobs.lock().unwrap();
        let template = jobs.values().next().unwrap().clone();
        for index in 0..MAX_GROUP_FILE_JOBS - original_keys.len() {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
            jobs.insert(
                (EventId::new(bytes), template.recipient.ed25519_pub),
                template.clone(),
            );
        }
        assert_eq!(jobs.len(), MAX_GROUP_FILE_JOBS);
    }
    node.retry_group_file_delivery().await;
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .repair_after
            .is_none(),
        "a full queue cannot acknowledge the unvisited discovery page"
    );
    assert!(
        node.group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .values()
            .any(|job| job.retry_after.is_some()),
        "full discovery capacity must not prevent existing work advancing"
    );
    node.group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .retain(|key, _| original_keys.contains(key));
    node.refill_group_file_delivery().unwrap();
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .repair_after
            .is_some(),
        "discovery resumes after capacity returns"
    );
}

fn unrelated_file_row(index: u64) -> super::super::received_log::ReceivedEntry {
    let mut id = [217; 32];
    id[..8].copy_from_slice(&index.to_be_bytes());
    super::super::received_log::ReceivedEntry {
        event_id: EventId::new(id),
        conversation: ConversationId::new([216; 32]),
        from: "unrelated".into(),
        wall_clock: 1,
        plaintext: vec![1],
    }
}

#[tokio::test]
async fn group_file_consent_page_reloads_after_a_source_change() {
    let root = tempfile::tempdir().unwrap();
    let node = node(root.path());
    let peer = DeviceIdentity::generate();
    let channel = node
        .create_channel("Shared", vec![peer.public()])
        .await
        .unwrap();
    crate::node::test_support::settle_group_metadata(&node, channel);
    let source = node
        .channel_checkpoints
        .source_binding(channel)
        .unwrap()
        .unwrap();
    let mut page = GroupOfferPage::default();
    let load = || {
        node.channel_checkpoints
            .published_projection_at(channel, Some(source))?
            .ok_or(LogError::StaleCursor)
    };
    page.projection(source, load).unwrap();
    page.projection(source, || panic!("unchanged source"))
        .unwrap();
    append_history(&node, channel, 1);
    crate::node::test_support::settle_group_metadata(&node, channel);
    let newer = node
        .channel_checkpoints
        .source_binding(channel)
        .unwrap()
        .unwrap();
    assert!(source != newer);
    assert!(matches!(
        page.projection(newer, load),
        Err(LogError::StaleCursor)
    ));
    let before = node.channel_checkpoints.projection_hydrations();
    page.projection(newer, || {
        node.channel_checkpoints
            .published_projection_at(channel, Some(newer))?
            .ok_or(LogError::StaleCursor)
    })
    .unwrap();
    page.projection(newer, || panic!("replacement source"))
        .unwrap();
    assert_eq!(node.channel_checkpoints.projection_hydrations(), before + 1);
}

#[tokio::test]
async fn group_file_refill_shares_one_consent_read_per_bounded_set_of_pairs() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let (key, job) = node
        .group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .pop_first()
        .unwrap();
    let mut offers = vec![(fixture.manifest, fixture.file)];
    let source = fixture._root.path().join("more.bin");
    for n in 1..=3 {
        std::fs::write(&source, vec![n; 77]).unwrap();
        offers.push(
            node.enqueue_file_channel_progress_expiring_if(
                fixture.channel,
                &source,
                crate::file::FileKind::File,
                |_| {},
                None,
                |commit| commit(),
            )
            .await
            .unwrap(),
        );
        crate::node::test_support::settle_group_metadata(node, fixture.channel);
    }
    use crate::node::filebook::indexed::OWNER_CHECKS;
    node.group_file_delivery.jobs.lock().unwrap().clear();
    for &(manifest, file) in &offers {
        for peer in &fixture.peers {
            node.files
                .lock()
                .unwrap()
                .settle_attachment_custody(file, manifest, &peer.public(), None)
                .unwrap();
        }
    }
    node.group_file_delivery.scan.lock().unwrap().repair_after = None;
    let before = OWNER_CHECKS.get();
    node.refill_group_file_delivery().unwrap();
    assert!(node.group_file_delivery.jobs.lock().unwrap().is_empty());
    assert_eq!(OWNER_CHECKS.get() - before, 2, "15 settled pairs then 5");
    let before = OWNER_CHECKS.get();
    node.refill_group_file_delivery().unwrap();
    assert_eq!(
        OWNER_CHECKS.get(),
        before,
        "quiet EOF must not probe custody"
    );
    for (manifest, file) in offers {
        for peer in &fixture.peers {
            let proof = node.historical_author(&peer.public().ed25519_pub).unwrap();
            let decision = Decision {
                file,
                manifest,
                sender: node.identity.public(),
                recipient: peer.public(),
                sender_account: Some(node.account_id()),
                recipient_account: proof.account_id().unwrap(),
                decision: ReceiveDecision::Declined,
                completion: None,
            };
            let event = decision.event(peer, 1).unwrap();
            assert!(
                node.accept_file_consent_event(&event, &peer.public())
                    .unwrap()
            );
        }
    }
    node.group_file_delivery.jobs.lock().unwrap().clear();
    let counts = || {
        let store = node.file_consent.lock().unwrap();
        (
            store.admission_batches.get(),
            store.decision_snapshot_reads.get(),
        )
    };
    for _ in 0..2 {
        node.group_file_delivery.scan.lock().unwrap().repair_after = None;
        let (batches, decisions) = counts();
        node.refill_group_file_delivery().unwrap();
        assert_eq!(counts(), (batches + 2, decisions + 20), "15 pairs then 5");
        assert!(node.group_file_delivery.jobs.lock().unwrap().is_empty());
    }
    let settled = counts();
    node.refill_group_file_delivery().unwrap();
    assert_eq!(counts(), settled, "quiet EOF must not probe any decisions");

    node.group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .insert(key, job);
    node.group_file_delivery.scan.lock().unwrap().repair_after = None;
    node.refill_group_file_delivery().unwrap();
    assert_eq!(
        counts(),
        (settled.0 + 2, settled.1 + 19),
        "four unqueued peers on the first offer, then three complete groups of five"
    );
}

#[tokio::test]
async fn group_file_sparse_repair_batches_authored_headers_in_transcript_order() {
    use crate::storage::database::observations::READ_GUARDS;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let refill = || {
        let before = READ_GUARDS.get();
        node.refill_group_file_delivery().unwrap();
        READ_GUARDS.get() - before
    };
    refill();
    node.group_file_delivery.scan.lock().unwrap().repair_after = None;
    let baseline = refill();
    let mut row = unrelated_file_row(0);
    row.from = node.user_id();
    row.plaintext = node
        .received_files
        .lock()
        .unwrap()
        .entry(fixture.manifest)
        .unwrap()
        .unwrap()
        .plaintext;
    let jobs = node.group_file_delivery.jobs.lock().unwrap().len();
    for index in 1..=32 {
        row.event_id = unrelated_file_row(index).event_id;
        node.received_files
            .lock()
            .unwrap()
            .record_durable(&row)
            .unwrap();
    }
    // Missing retained headers cannot supply the group of a neighboring row.
    assert_eq!(refill(), baseline + 2, "two extra batches of 16 headers");
    assert_eq!(node.group_file_delivery.jobs.lock().unwrap().len(), jobs);
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .repair_after
            .is_some()
    );
}

#[tokio::test]
async fn group_file_repair_keeps_prefix_before_retiring_header() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let mut row = unrelated_file_row(219);
    row.from = node.user_id();
    row.plaintext = node
        .received_files
        .lock()
        .unwrap()
        .entry(fixture.manifest)
        .unwrap()
        .unwrap()
        .plaintext;
    let other = ConversationId::new([198; 32]);
    let event = Event::new(
        &node.identity,
        other,
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![1],
    );
    row.event_id = event.id;
    {
        let mut log = node.log.lock().unwrap();
        log.append_durable(event).unwrap();
        log.repository().unwrap().begin_retirement(&other).unwrap();
    }
    node.received_files
        .lock()
        .unwrap()
        .record_durable(&row)
        .unwrap();
    let page = node
        .received_files
        .lock()
        .unwrap()
        .authored_manifest_page(
            &node.user_id(),
            None,
            super::super::transcript_repository::TranscriptPageLimit::default(),
        )
        .unwrap();
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.rows[0].1, fixture.manifest);
    assert_eq!(page.rows[1].1, row.event_id);
    assert!(matches!(
        node.refill_group_file_delivery(),
        Err(LogError::ConversationRetiring)
    ));
    let scan = node.group_file_delivery.scan.lock().unwrap();
    assert_eq!(scan.cursor, Some(page.rows[0].0));
    assert!(scan.repair_after.is_none());
}

#[tokio::test]
async fn group_file_refill_failure_preserves_scan_and_attempts_independent_jobs() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let mut row = unrelated_file_row(218);
    // Fault selected metadata. Discovery defers before recipient admission.
    row.from = node.user_id();
    row.plaintext = node
        .received_files
        .lock()
        .unwrap()
        .entry(fixture.manifest)
        .unwrap()
        .unwrap()
        .plaintext;
    node.received_files
        .lock()
        .unwrap()
        .record_durable(&row)
        .unwrap();
    node.storage.database().transaction(|c| {
        c.execute("UPDATE transcript_rows SET sequence=x'0000000000000001' WHERE kind=3 AND row_key=?1", [row.event_id.as_bytes().as_slice()])?;
        Ok(())
    }).unwrap();
    assert!(node.refill_group_file_delivery().is_err());
    node.retry_group_file_delivery().await;
    assert!(
        node.group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .values()
            .any(|job| job.retry_after.is_some()),
        "scan corruption cannot starve independently retained work"
    );
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .repair_after
            .is_none(),
        "failed scan must not certify EOF"
    );
}

#[tokio::test]
async fn group_file_cancelled_exchange_retains_launch_deadline_and_fair_cursor() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    // Publish real readiness after registration but before the current probe.
    // The active exchange must reserve its own deadline after consuming it.
    let weak = Arc::downgrade(node);
    let channel = fixture.channel;
    let publications = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = publications.clone();
    *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, event| {
        if event == "group_file_dependency_registered"
            && let Some(node) = weak.upgrade()
        {
            node.wake_group_file_dependency(channel, Some((peer.ed25519_pub, peer.x25519_pub)));
            observed.fetch_add(1, Ordering::SeqCst);
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    for candidate in [&listener, &other_listener] {
        let relay = DeviceIdentity::generate();
        let proof = Announce::new_post_office(
            &relay,
            "Stalled relay",
            candidate.local_addr().unwrap().port(),
        );
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
    }
    let retry_node = Arc::clone(node);
    let task = tokio::spawn(async move {
        retry_node.retry_group_file_delivery().await;
    });
    let (_socket, _other_socket) = tokio::time::timeout(std::time::Duration::from_secs(4), async {
        tokio::try_join!(listener.accept(), other_listener.accept())
    })
    .await
    .expect("each recipient starts on a different relay while both handshakes are stalled")
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(publications.load(Ordering::SeqCst), 2);
    let key = node.group_file_delivery.cursor.lock().unwrap().unwrap();
    let jobs = node.group_file_delivery.jobs.lock().unwrap();
    assert!(
        jobs.get(&key).unwrap().retry_after.is_some(),
        "cancelling real pending handshake retains launch backoff"
    );
    assert!(
        jobs.iter()
            .any(|(other, job)| *other != key && job.retry_after.is_none()),
        "later independent jobs remain ready"
    );
}

#[tokio::test]
async fn group_file_unfinished_discovery_keeps_short_cadence_until_eof() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    // Match the producer's maintenance phase so unrelated legitimate work does
    // not invalidate the idle scheduling oracle below.
    for _ in 0..32 {
        node.retry_file_receives();
        node.maintain_media().unwrap();
        node.pull_pending_files().await;
        let downloading = node
            .files
            .lock()
            .unwrap()
            .download_schedule()
            .unwrap()
            .pending;
        if !downloading
            && !node.media_maintenance_pending().unwrap()
            && node.pending_channel_file().is_none()
        {
            break;
        }
    }
    assert!(
        !node
            .files
            .lock()
            .unwrap()
            .download_schedule()
            .unwrap()
            .pending
    );
    assert!(!node.media_maintenance_pending().unwrap());
    assert!(node.pending_channel_file().is_none());
    for job in node.group_file_delivery.jobs.lock().unwrap().values_mut() {
        job.retry_after = Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
    }
    for index in 0..super::super::transcript_repository::MAX_PAGE_ROWS {
        node.received_files
            .lock()
            .unwrap()
            .record_durable(&unrelated_file_row(index as u64))
            .unwrap();
    }
    node.refill_group_file_delivery().unwrap();
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .cursor
            .is_some()
    );
    assert!(
        node.group_file_work_pending(),
        "unfinished discovery retains short cadence despite cooled jobs"
    );
    let (wait, _) = node.group_file_schedule();
    assert!(
        wait <= std::time::Duration::from_secs(3),
        "the producer must shorten its current idle wait after discovering unfinished work: {wait:?}"
    );
    node.refill_group_file_delivery().unwrap();
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .cursor
            .is_none()
    );
    assert!(
        !node.group_file_work_pending(),
        "completed discovery and cooled jobs permit idle cadence"
    );
    let (wait, pending) = node.group_file_schedule();
    assert!(!pending);
    assert_eq!(
        wait,
        std::time::Duration::from_secs(300),
        "cooled EOF work permits sparse repair without shortening retained retry deadlines"
    );
    node.group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .values_mut()
        .next()
        .unwrap()
        .retry_after = Some(std::time::Instant::now() + std::time::Duration::from_secs(10));
    let (wait, _) = node.group_file_schedule();
    assert!(
        wait > std::time::Duration::ZERO && wait <= std::time::Duration::from_secs(10),
        "a retained future retry bounds the current idle wait"
    );
}

#[tokio::test]
async fn group_file_live_exchange_reuses_immutable_offer_between_current_checks() {
    assert_live_group_offer_checks("unchanged").await;
}

#[tokio::test]
async fn group_file_live_exchange_rechecks_consent_membership_and_source() {
    for change in ["consent", "membership", "source", "row_rewrite"] {
        assert_live_group_offer_checks(change).await;
    }
}

async fn assert_live_group_offer_checks(change: &'static str) {
    use futures_util::FutureExt;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    node.refill_group_file_delivery().unwrap();
    let recipient = {
        let mut jobs = node.group_file_delivery.jobs.lock().unwrap();
        for job in jobs.values_mut() {
            job.retry_after =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
        }
        let job = jobs.values_mut().next().unwrap();
        job.retry_after = None;
        job.recipient.clone()
    };
    let signer = fixture
        .peers
        .iter()
        .find(|peer| peer.public() == recipient)
        .unwrap();
    let proof = node.historical_author(&recipient.ed25519_pub).unwrap();
    let declined = super::super::file_consent::Decision {
        file: fixture.file,
        manifest: fixture.manifest,
        sender: node.identity.public(),
        recipient: recipient.clone(),
        sender_account: Some(node.account_id()),
        recipient_account: proof.account_id().unwrap(),
        decision: ReceiveDecision::Declined,
        completion: None,
    }
    .event(signer, 1)
    .unwrap();
    let leave = {
        let log = node.log.lock().unwrap();
        let (parents, lamport) = log.prepare(&fixture.channel).unwrap();
        Event::new(
            signer,
            fixture.channel,
            1,
            parents,
            lamport,
            1,
            EventKind::ChannelLeave,
            vec![],
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = DeviceIdentity::generate();
    let relay_public = relay.public();
    let relay_address = listener.local_addr().unwrap();
    let announce = Announce::new_post_office_with_account(
        &relay,
        &crate::identity::account::Account::generate(),
        "Cost relay",
        listener.local_addr().unwrap().port(),
    );
    assert!(announce.valid_presence());
    node.roster
        .lock()
        .unwrap()
        .update(&announce, "127.0.0.1".parse().unwrap(), &node.user_id());
    let relay_root = tempfile::tempdir().unwrap();
    let relay_keys = relay.secret_bytes();
    let store = Arc::new(Mutex::new(
        crate::postoffice::PostOffice::open(
            &relay_root.path().join("relay.log"),
            "pw",
            DeviceIdentity::from_secret_bytes(relay_keys.0, relay_keys.1),
        )
        .unwrap(),
    ));
    // Match the signed role advertised in the roster during authentication.
    // Own this one connection directly so fixture teardown also joins its server.
    store.lock().unwrap().require_opaque_envelopes();
    let expected_client = node.identity.public();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        stream.set_nodelay(true).unwrap();
        crate::transport::net::set_tcp_keepalive(&stream);
        let channel = crate::transport::SecureChannel::accept_with_presence(
            stream,
            &relay,
            Some(&announce),
            |peer| peer.public_identity() == &expected_client,
        )
        .await
        .unwrap();
        super::super::postbox::serve_relay_connection(channel, store).await;
    });
    // Qualify real authentication and one complete framed mailbox exchange
    // outside the measured custody attempt. Never prime the file payload itself.
    let setup = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        std::panic::AssertUnwindSafe(async {
            let mut channel = node.privacy_sync_dial(relay_address, &relay_public).await?;
            let mailbox = RelayMailbox::new(&node.identity, &recipient, &relay_public).unwrap();
            // A decoded legacy matched=false reply completes the framed capability
            // probe. Malformed replies or transport failures still fail setup.
            let incremental_supported =
                super::super::session::mailbox::negotiate(&mut channel, mailbox.id()).await?;
            assert!(
                !incremental_supported,
                "{change}: setup must preserve this fixture's legacy relay protocol"
            );
            node.recycle_sync_channel(channel);
            let (channel, reused) = node
                .privacy_sync_dial_with_reuse(relay_address, &relay_public)
                .await?;
            assert!(
                reused,
                "{change}: authenticated setup channel was not reusable"
            );
            node.recycle_sync_channel(channel);
            Ok::<_, super::super::session::SessionError>(())
        })
        .catch_unwind(),
    )
    .await;
    if !matches!(setup, Ok(Ok(Ok(())))) {
        server.abort();
        let _ = server.await;
        panic!("{change}: authenticated relay setup failed before measured custody: {setup:?}");
    }
    let observations = Arc::new(Mutex::new(Vec::new()));
    let recorded = observations.clone();
    let weak = Arc::downgrade(node);
    let channel = fixture.channel;
    let manifest = fixture.manifest;
    *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, stage| {
        let Some(value) = stage.strip_prefix("group_file_custody_checked ") else {
            return;
        };
        let node = weak.upgrade().unwrap();
        let allowed = value == "true";
        let mut observations = recorded.lock().unwrap();
        observations.push((allowed, node.received_files.lock().unwrap().body_reads()));
        // Check zero is pre-dial. Check one is the actual mailbox owner's
        // callback after the authenticated channel has been checked out.
        let admitted_mailbox = observations.len() == 2;
        drop(observations);
        if admitted_mailbox && allowed {
            match change {
                "consent" => {
                    node.accept_file_consent_event(&declined, &recipient)
                        .unwrap();
                }
                "membership" => {
                    node.log.lock().unwrap().append(leave.clone()).unwrap();
                    crate::node::test_support::settle_group_metadata(&node, channel);
                }
                "source" => {
                    node.log
                        .lock()
                        .unwrap()
                        .repository()
                        .unwrap()
                        .drop_conversation(&channel)
                        .unwrap();
                }
                "row_rewrite" => {
                    node.received_files
                        .lock()
                        .unwrap()
                        .remove_where(|row| row.event_id == manifest)
                        .unwrap();
                }
                _ => {}
            }
        }
    }));
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        std::panic::AssertUnwindSafe(node.retry_group_file_delivery()).catch_unwind(),
    )
    .await;
    *node.account_client_test_hook.lock().unwrap() = None;
    server.abort();
    let joined = server.await;
    if let Err(error) = joined {
        assert!(
            error.is_cancelled(),
            "{change}: owned relay server failed: {error}"
        );
    }
    result
        .unwrap_or_else(|error| panic!("{change}: measured live group mailbox watchdog: {error}"))
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    let observed = observations.lock().unwrap();
    assert!(
        observed.len() >= 3,
        "{change}: must observe preflight and multiple post-authentication mailbox current checks: {observed:?}"
    );
    assert!(
        observed[0].0,
        "{change}: preflight current check must be authorized"
    );
    assert!(
        observed[1].0,
        "{change}: admitted mailbox check must be authorized before mutation"
    );
    if change == "unchanged" {
        assert!(observed.iter().all(|step| step.0));
        assert_eq!(
            observed.last().unwrap().1,
            observed[0].1,
            "one admitted exchange must hydrate its immutable offer once; repeated current checks must retain fresh authority without rereading it: {observed:?}"
        );
    } else {
        assert!(
            observed.iter().skip(2).all(|step| !step.0),
            "{change} must revoke the next current check: {observed:?}"
        );
    }
}

#[tokio::test]
async fn group_file_control_decision_reads_authenticated_manifest_once() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let peer = fixture.peers[0].public();
    // Warm mutable authorization/completion projections before measuring.
    node.file_consent_controls(&peer, &[(fixture.file, fixture.manifest)], true)
        .unwrap();
    let before = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .body_read_counts();
    let writes = node
        .storage
        .database()
        .read(|c| Ok(c.total_changes()))
        .unwrap();
    let (_, signatures) = crate::eventlog::event::signature_observations::observe(|| {
        for _ in 0..3 {
            assert!(
                node.file_consent_controls(&peer, &[(fixture.file, fixture.manifest)], true)
                    .unwrap()
                    .is_empty()
            );
        }
    });
    assert_eq!(
        signatures, 0,
        "warm authenticated manifests reuse only their intrinsic signature proof"
    );
    let after = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .body_read_counts();
    assert_eq!(
        after.0 - before.0,
        3,
        "one authenticated body fetch per synchronous control decision"
    );
    assert_eq!(
        after.1 - before.1,
        3,
        "one authenticated decode per synchronous control decision"
    );
    assert_eq!(
        node.storage
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap(),
        writes,
        "unchanged consent must not write"
    );
}

fn install_equivalent_offer(fixture: &QueuedFixture, signer: &DeviceIdentity) -> Event {
    let node = &fixture.node;
    let peer = signer.public();
    // Install a peer-signed equivalent offer in the same retained transcript,
    // using the existing immutable transfer so the actual control owner runs.
    let mut row = node
        .received_files
        .lock()
        .unwrap()
        .entry(fixture.manifest)
        .unwrap()
        .unwrap();
    let event = {
        let mut log = node.log.lock().unwrap();
        let source = log.get(&fixture.manifest).unwrap().unwrap();
        let (parents, lamport) = log.prepare(&fixture.channel).unwrap();
        let sequence = log
            .next_sequence(&fixture.channel, &Author::from_ed25519(peer.ed25519_pub))
            .unwrap();
        let event = Event::new(
            signer,
            fixture.channel,
            sequence,
            parents,
            lamport,
            source.wall_clock,
            EventKind::FileManifest,
            source.ciphertext,
        );
        log.append(event.clone()).unwrap();
        event
    };
    row.event_id = event.id;
    row.from = peer.user_id();
    row.wall_clock = event.wall_clock;
    node.received_files
        .lock()
        .unwrap()
        .record_file_with_reception(&row, Some(&event), None)
        .unwrap();
    crate::node::test_support::settle_group_metadata(node, fixture.channel);
    event
}

#[tokio::test]
async fn download_admission_checks_every_equivalent_offer_before_routing() {
    use crate::node::attachment_consent::AttachmentPeerRole;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let file = fixture.file;
    let peer = fixture.peers[0].public();
    let first = install_equivalent_offer(&fixture, &fixture.peers[0]);
    let second = install_equivalent_offer(&fixture, &fixture.peers[1]);
    let third = install_equivalent_offer(&fixture, &fixture.peers[0]);
    node.decide_attachment(file, true).unwrap();
    let selected = node.incoming_offer(file, None, None).unwrap().unwrap();
    assert_eq!(selected.2, first.id.min(second.id).min(third.id));
    assert_eq!(
        node.accepted_download_source(file).unwrap(),
        Some((selected.2, selected.3))
    );
    assert_eq!(
        node.attachment_peer_role(file, &peer).unwrap(),
        AttachmentPeerRole::Sender(first.id)
    );
    assert_eq!(
        node.attachment_peer_role(file, &fixture.peers[1].public())
            .unwrap(),
        AttachmentPeerRole::Sender(second.id)
    );
    // A match cannot authorize an exchange before the remaining offers pass.
    node.log.lock().unwrap().fail_read_for(Some(third.id));
    assert!(node.attachment_peer_role(file, &peer).is_err());
    assert!(node.accepted_download_source(file).is_err());
    node.log.lock().unwrap().fail_read_for(None);
    assert_eq!(
        node.attachment_peer_role(file, &peer).unwrap(),
        AttachmentPeerRole::Sender(first.id)
    );
}

#[tokio::test]
async fn group_file_incoming_control_reuses_exact_retained_manifest_and_preserves_read_failure() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let peer = fixture.peers[0].public();
    let event = install_equivalent_offer(&fixture, &fixture.peers[0]);
    let offers = [(fixture.file, event.id)];
    let first = node.file_consent_controls(&peer, &offers, true).unwrap();
    assert_eq!(first.len(), 1);
    let decision = super::super::file_consent::Decision::open(&first[0]).unwrap();
    assert_eq!(decision.manifest, event.id);
    assert_eq!(decision.sender, peer);
    assert_eq!(decision.recipient, node.identity.public());
    // Initial publication has not yet crossed the persisted-control read
    // verifier. Warm that independent proof before measuring unchanged reads.
    assert_eq!(
        node.file_consent_controls(&peer, &offers, true).unwrap(),
        first
    );
    let before = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .body_read_counts();
    let writes = node
        .storage
        .database()
        .read(|c| Ok(c.total_changes()))
        .unwrap();
    use crate::node::filebook::indexed::MANIFEST_BODY_READS;
    let manifest_reads = MANIFEST_BODY_READS.get();
    let (_, signatures) = crate::eventlog::event::signature_observations::observe(|| {
        for _ in 0..3 {
            let controls = node.file_consent_controls(&peer, &offers, true).unwrap();
            assert_eq!(controls.len(), 1);
            assert_eq!(controls[0].id, first[0].id);
            assert_eq!(controls[0].sig, first[0].sig);
        }
    });
    assert_eq!(
        MANIFEST_BODY_READS.get() - manifest_reads,
        3,
        "each control checks its file binding once, including warm repeats"
    );
    let after = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .body_read_counts();
    assert_eq!((after.0 - before.0, after.1 - before.1), (3, 3));
    assert_eq!(
        signatures, 0,
        "warm unchanged controls reuse intrinsic proofs while every manifest is still read and authenticated"
    );
    assert_eq!(
        node.storage
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap(),
        writes
    );
    use crate::storage::database::observations::READ_GUARDS;
    let before = READ_GUARDS.get();
    let bindings = MANIFEST_BODY_READS.get();
    assert!(
        node.incoming_offer_with_retained_event(
            fixture.file,
            Some(event.id),
            Some(&peer),
            Some(&event)
        )
        .unwrap()
        .is_some()
    );
    assert_eq!(
        READ_GUARDS.get() - before,
        1,
        "one guarded read for the retained event scope and canonical file binding"
    );
    assert_eq!(MANIFEST_BODY_READS.get() - bindings, 1);
    node.log.lock().unwrap().fail_read_for(Some(event.id));
    assert!(
        node.incoming_offer_with_retained_event(
            ConversationId::new([0x31; 32]),
            Some(event.id),
            Some(&peer),
            Some(&event),
        )
        .unwrap()
        .is_none(),
        "a missing file binding needs no scope read"
    );
    assert!(
        node.incoming_offer_with_retained_event(
            fixture.file,
            Some(event.id),
            Some(&peer),
            Some(&event)
        )
        .is_err(),
        "retained-body reuse must preserve a current read failure"
    );
    node.log.lock().unwrap().fail_read_for(None);
    assert!(
        node.incoming_offer_with_retained_event(
            fixture.file,
            Some(event.id),
            Some(&peer),
            Some(&event)
        )
        .unwrap()
        .is_some(),
        "the same offer recovers when its owner becomes readable"
    );

    // An independent log must never consult this file book's event table.
    let directory = tempfile::tempdir().unwrap();
    let other = self::node(directory.path());
    let book = node.files.lock().unwrap().clone();
    let before = READ_GUARDS.get();
    let snapshot = {
        let log = other.log.lock().unwrap();
        book.retained_offer_snapshot(fixture.file, &event, &log)
            .unwrap()
            .unwrap()
    };
    assert!(snapshot.validate().unwrap().is_none());
    assert_eq!(READ_GUARDS.get() - before, 2);

    node.log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .begin_retirement(&event.conversation_id)
        .unwrap();
    assert!(matches!(
        node.incoming_offer_with_retained_event(
            fixture.file,
            Some(event.id),
            Some(&peer),
            Some(&event),
        ),
        Err(LogError::ConversationRetiring)
    ));
}

#[tokio::test]
async fn group_file_blocked_checkpoint_keeps_backoff_without_repeated_offer_reads() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let jobs: Vec<_> = node
        .group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .values()
        .cloned()
        .collect();
    for job in &jobs {
        assert!(settle_job(node, job));
    }
    node.refill_group_file_delivery().unwrap();
    let (key, job) = {
        let mut queued = node.group_file_delivery.jobs.lock().unwrap();
        for job in queued.values_mut() {
            job.retry_after =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
        }
        let (key, job) = queued.iter_mut().next().unwrap();
        job.retry_after = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        job.retry_delay = std::time::Duration::from_secs(12);
        (*key, job.clone())
    };
    // The fixture has no running channel owner. This real append leaves its
    // published checkpoint stale until that owner is explicitly advanced.
    append_history(node, fixture.channel, 1);
    assert!(
        matches!(
            node.group_file_custody_with_attempt(&job, Some(&AttemptOffer::default())),
            Err(LogError::StaleCursor)
        ),
        "the held dependency must actually reject current custody authorization"
    );
    node.retry_group_file_delivery().await;
    {
        let queued = node.group_file_delivery.jobs.lock().unwrap();
        assert_eq!(
            queued.len(),
            5,
            "unavailable authority must not discard durable pending work"
        );
        let waiting = queued.get(&key).unwrap();
        assert!(
            waiting
                .retry_after
                .is_some_and(|deadline| deadline > std::time::Instant::now()),
            "an unchanged blocked checkpoint is not finite preparation progress and must retain the launch deadline"
        );
        assert!(waiting.retry_delay >= std::time::Duration::from_secs(12));
    }
    let reads = node.received_files.lock().unwrap().body_reads();
    node.retry_group_file_delivery().await;
    assert_eq!(
        node.received_files.lock().unwrap().body_reads(),
        reads,
        "an observer wake before recovery must not hydrate the same blocked offer again"
    );
    let observed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = observed.clone();
    let weak = Arc::downgrade(node);
    *node.channel_metadata_install_test_hook.lock().unwrap() = Some(Box::new(move || {
        let node = weak.upgrade().unwrap();
        assert!(node.log.try_lock().is_ok());
        assert!(node.channels.try_lock().is_ok());
        let jobs = node.group_file_delivery.jobs.lock().unwrap();
        let blocked = jobs.get(&key).unwrap();
        assert!(
            blocked.waiting_dependency && blocked.retry_after.is_some(),
            "canonical publication must not wake custody before membership installation"
        );
        seen.store(true, std::sync::atomic::Ordering::Release);
    }));
    crate::node::test_support::settle_group_metadata(node, fixture.channel);
    assert!(observed.load(std::sync::atomic::Ordering::Acquire));
    assert!(
        node.group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .get(&key)
            .unwrap()
            .retry_after
            .is_none(),
        "actual checkpoint publication must wake the same waiting job before its backoff expires"
    );
    for _ in 0..4096 {
        node.retry_group_file_delivery().await;
        let settled = {
            let queued = node.group_file_delivery.jobs.lock().unwrap();
            let job = queued.get(&key).unwrap();
            !job.waiting_dependency && job.retry_after.is_some()
        };
        if settled {
            break;
        }
    }
    let queued = node.group_file_delivery.jobs.lock().unwrap();
    let resumed = queued.get(&key).unwrap();
    assert!(
        !resumed.waiting_dependency && resumed.retry_after.is_some(),
        "finite preparation must converge and resume normal custody retry after recovery"
    );
}

#[tokio::test]
async fn group_file_deferred_discovery_without_jobs_resumes_on_checkpoint_publication() {
    use futures_util::FutureExt;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    node.refill_group_file_delivery().unwrap();
    node.group_file_delivery.jobs.lock().unwrap().clear();
    append_history(node, fixture.channel, 1);
    // The append leaves the checkpoint stale. An attachment change, rather
    // than the ordinary message itself, requests discovery of that dependency.
    node.note_file_change();
    assert!(matches!(
        node.refill_group_file_delivery(),
        Err(LogError::StaleCursor)
    ));
    assert!(node.group_file_delivery.jobs.lock().unwrap().is_empty());
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .deferred
            .is_some()
    );
    assert!(
        node.group_file_retry_delay()
            .is_some_and(|delay| delay > std::time::Duration::ZERO)
    );
    let reads = node.received_files.lock().unwrap().body_reads();
    node.refill_group_file_delivery().unwrap();
    assert_eq!(
        node.received_files.lock().unwrap().body_reads(),
        reads,
        "failed discovery owns its short deadline even without an active job"
    );
    while node.group_file_notify.notified().now_or_never().is_some() {}
    crate::node::test_support::settle_group_metadata(node, fixture.channel);
    assert!(
        node.group_file_delivery
            .scan
            .lock()
            .unwrap()
            .deferred
            .is_none()
    );
    assert!(
        node.group_file_notify.notified().now_or_never().is_some(),
        "actual readiness wakes discovery even without a job waiter"
    );
    let _ = node.refill_group_file_delivery();
    assert!(
        node.received_files.lock().unwrap().body_reads() > reads,
        "readiness bypasses the discovery hold before three seconds elapse"
    );
}

#[tokio::test]
async fn group_file_expired_discovery_hold_is_consumed_before_source_error() {
    use crate::node::transcript_repository::take_header_reads_for_test as take_reads;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    node.refill_group_file_delivery().unwrap();
    node.group_file_delivery.jobs.lock().unwrap().clear();
    append_history(node, fixture.channel, 1);
    // The append leaves the checkpoint stale. An attachment change, rather
    // than the ordinary message itself, requests discovery of that dependency.
    node.note_file_change();
    assert!(matches!(
        node.refill_group_file_delivery(),
        Err(LogError::StaleCursor)
    ));
    let old_input = {
        let mut scan = node.group_file_delivery.scan.lock().unwrap();
        scan.deferred.as_mut().unwrap().at =
            std::time::Instant::now() - std::time::Duration::from_secs(1);
        scan.input
    };
    let expected = node.group_file_discovery_input().unwrap();
    let (schema, records) = node
        .storage
        .database()
        .read(|c| {
            let schema: String = c.query_row(
                "SELECT sql FROM sqlite_master WHERE name='participant_destructive_revisions'",
                [],
                |row| row.get(0),
            )?;
            let mut statement =
                c.prepare("SELECT domain,revision FROM participant_destructive_revisions")?;
            let records = statement
                .query_map([], |row| {
                    Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((schema, records))
        })
        .unwrap();
    // A real metadata read error precedes transcript discovery. No fault shim
    // stands in for the source owner's failed read.
    node.storage
        .database()
        .transaction(|c| {
            c.execute_batch("DROP TABLE participant_destructive_revisions")?;
            Ok(())
        })
        .unwrap();
    assert!(node.refill_group_file_delivery().is_err());
    let scan = node.group_file_delivery.scan.lock().unwrap();
    assert!(
        scan.deferred.is_none(),
        "a source error cannot retain an expired zero-delay retry hold"
    );
    assert_eq!(
        scan.input, old_input,
        "failed source reads never acknowledge discovery input"
    );
    drop(scan);
    assert!(node.group_file_retry_delay().is_none());
    node.storage
        .database()
        .transaction(|c| {
            c.execute_batch(&schema)?;
            for (domain, revision) in &records {
                c.execute(
                    "INSERT INTO participant_destructive_revisions VALUES(?1,?2)",
                    rusqlite::params![domain, revision],
                )?;
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(
        node.group_file_discovery_input().unwrap(),
        expected,
        "restoring the real source permits a fresh valid observation"
    );
    take_reads();
    assert!(
        matches!(
            node.refill_group_file_delivery(),
            Err(LogError::StaleCursor)
        ),
        "source recovery resumes the actual still-blocked checkpoint attempt"
    );
    assert!(take_reads() > 0);
    assert!(
        node.group_file_retry_delay()
            .is_some_and(|delay| delay > std::time::Duration::ZERO)
    );
}

#[tokio::test]
async fn completed_channel_reception_keeps_unchanged_group_file_dependency_backoff() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    crate::node::test_support::settle_group_metadata(node, fixture.channel);
    // Exercise the real reception completion path before arming a waiter. The
    // finite canonical/presentation setup must not be mistaken for a no-op.
    for _ in 0..256 {
        node.process_channel_reception_inner(fixture.channel, "catch_up")
            .unwrap();
        if !node.channel_plaintext_pending_for_test(fixture.channel) {
            break;
        }
    }
    assert!(
        !node.channel_plaintext_pending_for_test(fixture.channel),
        "the real reception lane must finish before arming the no-op regression"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3600);
    {
        let mut jobs = node.group_file_delivery.jobs.lock().unwrap();
        assert!(!jobs.is_empty());
        for job in jobs.values_mut() {
            job.waiting_dependency = true;
            job.retry_after = Some(deadline);
        }
    }
    for _ in 0..3 {
        node.process_channel_reception_inner(fixture.channel, "catch_up")
            .unwrap();
        let jobs = node.group_file_delivery.jobs.lock().unwrap();
        assert!(
            jobs.values()
                .all(|job| job.waiting_dependency && job.retry_after == Some(deadline)),
            "completed unchanged reception must not consume blocked authorization backoff"
        );
    }
    node.wake_group_file_checkpoint(fixture.channel);
    assert!(
        node.group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .values()
            .all(|job| !job.waiting_dependency && job.retry_after.is_none()),
        "a matching dependency publication must still clear the same deadlines"
    );
}

#[tokio::test]
async fn group_file_dependency_wake_matches_complete_recipient_and_channel() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let (key, recipient) = {
        let mut jobs = node.group_file_delivery.jobs.lock().unwrap();
        for job in jobs.values_mut() {
            job.waiting_dependency = true;
            job.retry_after = Some(std::time::Instant::now() + std::time::Duration::from_secs(60));
        }
        let (key, job) = jobs.iter().next().unwrap();
        (*key, job.recipient.clone())
    };
    node.wake_group_file_dependency(ConversationId::new([255; 32]), None);
    let mut wrong_key = recipient.x25519_pub;
    wrong_key[0] ^= 1;
    node.wake_group_file_dependency(fixture.channel, Some((recipient.ed25519_pub, wrong_key)));
    assert!(
        node.group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .values()
            .all(|job| job.retry_after.is_some())
    );
    node.wake_group_file_dependency(
        fixture.channel,
        Some((recipient.ed25519_pub, recipient.x25519_pub)),
    );
    node.wake_group_file_dependency(
        fixture.channel,
        Some((recipient.ed25519_pub, recipient.x25519_pub)),
    );
    let jobs = node.group_file_delivery.jobs.lock().unwrap();
    assert!(jobs[&key].retry_after.is_none());
    assert!(!jobs[&key].waiting_dependency);
    assert!(
        jobs.iter()
            .filter(|(other, _)| **other != key)
            .all(|(_, job)| job.waiting_dependency && job.retry_after.is_some())
    );
}

#[tokio::test]
async fn isolated_file_lane_group_pending_preserves_receive_backoff() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    for _ in 0..16 {
        node.retry_file_receives();
        let generation = node
            .attachment_consent
            .lock()
            .unwrap()
            .generation()
            .unwrap();
        node.files
            .lock()
            .unwrap()
            .discover_downloads(generation)
            .unwrap();
        node.maintain_media().unwrap();
        if !node
            .files
            .lock()
            .unwrap()
            .download_schedule()
            .unwrap()
            .preparing
            && !node.media_maintenance_pending().unwrap()
        {
            break;
        }
    }
    assert!(
        !node
            .files
            .lock()
            .unwrap()
            .download_schedule()
            .unwrap()
            .preparing
    );
    assert!(!node.media_maintenance_pending().unwrap());
    assert!(
        node.group_file_work_pending(),
        "fixture retains outgoing work"
    );
    let (wait, _) = node.file_pull_schedule(std::time::Duration::from_secs(300), false);
    assert!(
        wait >= std::time::Duration::from_secs(300),
        "outgoing group preparation must not force receive/download retries: {wait:?}"
    );
}

#[tokio::test]
async fn isolated_file_lane_group_notifications_do_not_wake_receives() {
    use futures_util::FutureExt;
    use std::time::Duration;
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    while node.file_pull_notify.notified().now_or_never().is_some() {}
    while node.group_file_notify.notified().now_or_never().is_some() {}
    node.group_file_delivery.jobs.lock().unwrap().clear();
    for _ in 0..64 {
        match node.queue_group_file_delivery(fixture.file, fixture.manifest) {
            Ok(()) | Err(LogError::StaleCursor) => {}
            Err(error) => panic!("unexpected queue error: {error}"),
        }
        if !node.group_file_delivery.jobs.lock().unwrap().is_empty() {
            break;
        }
    }
    assert!(!node.group_file_delivery.jobs.lock().unwrap().is_empty());
    assert!(
        node.group_file_notify.notified().now_or_never().is_some(),
        "outgoing custody must retain a wake for its own producer"
    );
    let mut network = node.network_changes.subscribe();
    let mut roster = node.subscribe_roster_changes();
    let mut available = node.subscribe_sibling_availability();
    let mut channels = node.subscribe_channel_changes();
    let mut peers = node.file_pull_peers();
    assert!(
        tokio::time::timeout(
            Duration::from_millis(30),
            node.wait_for_file_pull(
                &mut network,
                &mut roster,
                &mut available,
                &mut channels,
                &mut peers,
                tokio::time::Instant::now() + Duration::from_secs(300)
            )
        )
        .await
        .is_err(),
        "queuing outgoing custody must not wake the receiving producer"
    );
}

#[tokio::test]
async fn group_file_authorization_storage_failure_waits_for_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let node = node(root.path());
    let peer = DeviceIdentity::generate();
    let channel = node
        .create_channel("Repair custody", vec![peer.public()])
        .await
        .unwrap();
    let event = append_history(&node, channel, 128);
    crate::node::test_support::settle_group_metadata(&node, channel);
    assert!(matches!(
        node.group_file_outgoing_contains(channel, event, &peer.public()),
        Err(LogError::StaleCursor)
    ));
    node.storage.database().transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER fail_group_selection BEFORE UPDATE ON participant_work.participant_sync_progress BEGIN SELECT RAISE(ABORT,'injected group preparation failure'); END")?;
        Ok(())
    }).unwrap();
    AUTHORIZATION_PREPARE_CALLS.with(|calls| calls.set(0));
    assert!(
        node.advance_group_file_authorization_on(
            &mut node.group_file_delivery.authorization.lock().unwrap()
        )
        .is_err()
    );
    assert_eq!(AUTHORIZATION_PREPARE_CALLS.with(|calls| calls.get()), 1);
    assert!(
        !node.group_file_work_pending(),
        "failed orphan must cool rather than demand immediate work"
    );
    assert!(node.group_file_retry_delay().is_some());
    for _ in 0..4 {
        assert!(matches!(
            node.group_file_outgoing_contains(channel, event, &peer.public()),
            Err(LogError::StaleCursor)
        ));
        node.retry_group_file_delivery().await;
    }
    assert_eq!(
        AUTHORIZATION_PREPARE_CALLS.with(|calls| calls.get()),
        1,
        "cooling must precede the real SQL preparation boundary"
    );
    let key = (
        *channel.as_bytes(),
        peer.public().ed25519_pub,
        peer.public().x25519_pub,
    );
    let deadline = node.group_file_delivery.authorization.lock().unwrap()[&key]
        .repair_after
        .unwrap();
    assert!(deadline > std::time::Instant::now());
    assert!(
        matches!(node.group_file_outgoing_probe(channel,event,&peer.public()), Ok(AuthorizationProbe::Cooling(at)) if at == deadline)
    );
    assert_eq!(
        node.group_file_delivery.authorization.lock().unwrap()[&key].repair_after,
        Some(deadline)
    );
    // The same retained upload retries once its owner deadline expires.
    node.group_file_delivery
        .authorization
        .lock()
        .unwrap()
        .get_mut(&key)
        .unwrap()
        .repair_after = Some(std::time::Instant::now());
    assert!(
        node.advance_group_file_authorization_on(
            &mut node.group_file_delivery.authorization.lock().unwrap()
        )
        .is_err()
    );
    assert_eq!(AUTHORIZATION_PREPARE_CALLS.with(|calls| calls.get()), 2);
    node.storage
        .database()
        .transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_group_selection")?;
            Ok(())
        })
        .unwrap();
    let held = node.group_file_delivery.authorization.lock().unwrap()[&key].repair_after;
    let healthy = node
        .create_channel("Healthy custody", vec![peer.public()])
        .await
        .unwrap();
    let healthy_event = append_history(&node, healthy, 32);
    crate::node::test_support::settle_group_metadata(&node, healthy);
    assert!(settle_contains(
        &node,
        healthy,
        healthy_event,
        &peer.public()
    ));
    assert_eq!(
        node.group_file_delivery.authorization.lock().unwrap()[&key].repair_after,
        held,
        "unrelated healthy readiness cannot renew or clear a failed scope"
    );
    node.wake_group_file_checkpoint(channel);
    assert!(node.group_file_work_pending());
    assert!(settle_contains(&node, channel, event, &peer.public()));
}

#[tokio::test]
async fn group_file_four_failed_views_preserve_fifth_admission_deadline() {
    let root = tempfile::tempdir().unwrap();
    let node = node(root.path());
    let peers: Vec<_> = (0..5).map(|_| DeviceIdentity::generate()).collect();
    let channel = node
        .create_channel(
            "Failed custody",
            peers.iter().map(DeviceIdentity::public).collect(),
        )
        .await
        .unwrap();
    let event = append_history(&node, channel, 128);
    crate::node::test_support::settle_group_metadata(&node, channel);
    for peer in &peers[..4] {
        assert!(matches!(
            node.group_file_outgoing_contains(channel, event, &peer.public()),
            Err(LogError::StaleCursor)
        ));
    }
    node.storage.database().transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER fail_group_selection BEFORE UPDATE ON participant_work.participant_sync_progress BEGIN SELECT RAISE(ABORT,'injected group preparation failure'); END")?;
        Ok(())
    }).unwrap();
    AUTHORIZATION_PREPARE_CALLS.with(|calls| calls.set(0));
    for _ in 0..4 {
        assert!(
            node.advance_group_file_authorization_on(
                &mut node.group_file_delivery.authorization.lock().unwrap()
            )
            .is_err()
        );
    }
    let earliest = node
        .group_file_delivery
        .authorization
        .lock()
        .unwrap()
        .values()
        .filter_map(|v| v.repair_after)
        .min()
        .unwrap();
    for _ in 0..4 {
        assert!(
            matches!(node.group_file_outgoing_probe(channel,event,&peers[4].public()),Ok(AuthorizationProbe::Cooling(at)) if at == earliest)
        );
        node.retry_group_file_delivery().await;
    }
    assert_eq!(AUTHORIZATION_PREPARE_CALLS.with(|calls| calls.get()), 4);
    assert_eq!(
        node.group_file_delivery.authorization.lock().unwrap().len(),
        4
    );
    assert!(!node.group_file_work_pending());
    node.storage
        .database()
        .transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_group_selection")?;
            Ok(())
        })
        .unwrap();
    node.wake_group_file_checkpoint(channel);
    for _ in 0..512 {
        node.retry_group_file_delivery().await;
        if !node.group_file_work_pending() {
            break;
        }
    }
    assert!(settle_contains(&node, channel, event, &peers[4].public()));
}

#[tokio::test]
async fn group_file_queued_authorization_failure_retains_dependency_deadline() {
    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let peer = fixture.peers[0].public();
    node.group_file_delivery
        .authorization
        .lock()
        .unwrap()
        .clear();
    for job in node.group_file_delivery.jobs.lock().unwrap().values_mut() {
        *job.authorization_stamp.lock().unwrap() = None;
        // The real owner admits two due jobs per pass; select this exact peer.
        if job.recipient != peer {
            job.retry_after = Some(std::time::Instant::now() + AUTHORIZATION_REPAIR);
        }
    }
    assert!(matches!(
        node.group_file_outgoing_contains(fixture.channel, fixture.manifest, &peer),
        Err(LogError::StaleCursor)
    ));
    node.storage.database().transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER fail_group_selection BEFORE UPDATE ON participant_work.participant_sync_progress BEGIN SELECT RAISE(ABORT,'injected group preparation failure'); END")?;
        Ok(())
    }).unwrap();
    assert!(
        node.advance_group_file_authorization_on(
            &mut node.group_file_delivery.authorization.lock().unwrap()
        )
        .is_err()
    );
    let scope = (
        *fixture.channel.as_bytes(),
        peer.ed25519_pub,
        peer.x25519_pub,
    );
    let deadline = node.group_file_delivery.authorization.lock().unwrap()[&scope]
        .repair_after
        .unwrap();
    node.retry_group_file_delivery().await;
    {
        let jobs = node.group_file_delivery.jobs.lock().unwrap();
        let job = jobs.values().find(|job| job.recipient == peer).unwrap();
        assert!(job.waiting_dependency);
        assert_eq!(job.retry_after, Some(deadline));
    }
    node.storage
        .database()
        .transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_group_selection")?;
            Ok(())
        })
        .unwrap();
    node.wake_group_file_checkpoint(fixture.channel);
    {
        let jobs = node.group_file_delivery.jobs.lock().unwrap();
        let job = jobs.values().find(|job| job.recipient == peer).unwrap();
        assert!(!job.waiting_dependency);
        assert_eq!(job.retry_after, None);
    }
    assert!(settle_contains(
        node,
        fixture.channel,
        fixture.manifest,
        &peer
    ));
}

#[tokio::test]
async fn group_file_failed_authorization_receipt_cannot_hide_waiting_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let node = node(root.path());
    let peer = DeviceIdentity::generate();
    let channel = node
        .create_channel("Checkpoint race", vec![peer.public()])
        .await
        .unwrap();
    let event = append_history(&node, channel, 128);
    crate::node::test_support::settle_group_metadata(&node, channel);
    assert!(matches!(
        node.group_file_outgoing_contains(channel, event, &peer.public()),
        Err(LogError::StaleCursor)
    ));
    node.storage.database().transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER fail_group_selection BEFORE UPDATE ON participant_work.participant_sync_progress BEGIN SELECT RAISE(ABORT,'injected group preparation failure'); END")?;
        Ok(())
    }).unwrap();
    let key = (
        *channel.as_bytes(),
        peer.public().ed25519_pub,
        peer.public().x25519_pub,
    );
    let mut views = node.group_file_delivery.authorization.lock().unwrap();
    let progress = views[&key].upload.preparation_progress();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let publisher_node = node.clone();
    let publisher = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        publisher_node.wake_group_file_checkpoint(channel);
        done_tx.send(()).unwrap();
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        done_rx.try_recv().is_err(),
        "publication must wait for the actual authorization owner"
    );
    assert!(
        node.advance_group_file_authorization_on(&mut views)
            .is_err()
    );
    assert!(views[&key].repair_after.is_some());
    assert_eq!(
        views[&key].upload.preparation_progress(),
        progress,
        "failed SQL must retain the same finite selection progress"
    );
    // Source recovery finishes before publication can acquire the receipt owner.
    node.storage
        .database()
        .transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_group_selection")?;
            Ok(())
        })
        .unwrap();
    drop(views);
    let published = done_rx.recv_timeout(std::time::Duration::from_secs(5));
    publisher.join().unwrap();
    published.expect("checkpoint must progress after authorization releases its owner");
    assert!(
        node.group_file_delivery.authorization.lock().unwrap()[&key]
            .repair_after
            .is_none()
    );
    assert!(node.group_file_work_pending());
    assert!(settle_contains(&node, channel, event, &peer.public()));
}

#[tokio::test]
async fn group_file_attempt_rechecks_bytes_without_redecoding_unchanged_chunk_manifests() {
    use crate::node::filebook::indexed::{MANIFEST_BODY_READS, MANIFEST_DECODES};
    use crate::storage::database::observations::READ_GUARDS;

    let fixture = queued_fixture().await;
    let node = &fixture.node;
    let job = node
        .group_file_delivery
        .jobs
        .lock()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    assert!(settle_job(node, &job));
    let attempt = AttemptOffer::default();
    assert!(node.group_file_custody_current(&job, &attempt));
    let reads = MANIFEST_BODY_READS.get();
    let decodes = MANIFEST_DECODES.get();
    let guards = READ_GUARDS.get();
    for _ in 0..8 {
        assert!(node.group_file_custody_current(&job, &attempt));
    }
    eprintln!(
        "eight checks: guards={}, body_reads={}, decodes={}",
        READ_GUARDS.get() - guards,
        MANIFEST_BODY_READS.get() - reads,
        MANIFEST_DECODES.get() - decodes
    );
    assert!(
        READ_GUARDS.get() - guards <= 104,
        "eight warm grants must share withdrawal, visibility and projection capture"
    );
    assert_eq!(MANIFEST_BODY_READS.get() - reads, 8);
    assert_eq!(MANIFEST_DECODES.get() - decodes, 0);
    assert!(node.group_file_custody_current(&job, &AttemptOffer::default()));
    assert_eq!(MANIFEST_DECODES.get() - decodes, 1);
    let db = node.storage.database();
    let binding: Vec<u8> = db
        .transaction(|c| {
            let file = [job.file.as_bytes().as_slice()];
            let original: Vec<u8> = c.query_row(
                "SELECT digest FROM file_book_bindings WHERE file=?1",
                file,
                |r| r.get(0),
            )?;
            assert_eq!(
                c.execute(
                    "UPDATE file_book_bindings SET digest=zeroblob(32) WHERE file=?1",
                    file
                )?,
                1
            );
            Ok(original)
        })
        .unwrap();
    assert!(
        node.group_file_custody_with_attempt(&job, Some(&attempt))
            .is_err()
    );
    db.transaction(|c| {
        assert_eq!(
            c.execute(
                "UPDATE file_book_bindings SET digest=?1 WHERE file=?2",
                rusqlite::params![binding, job.file.as_bytes().as_slice()]
            )?,
            1
        );
        Ok(())
    })
    .unwrap();
    assert!(node.group_file_custody_current(&job, &attempt));
    let before = READ_GUARDS.get();
    assert!(
        node.has_group_file_custody_source(job.file, Some(&attempt))
            .unwrap()
    );
    let warm = READ_GUARDS.get() - before;
    let before = READ_GUARDS.get();
    assert!(node.has_group_file_custody_source(job.file, None).unwrap());
    assert_eq!(READ_GUARDS.get() - before, warm + 1);
    node.storage.database().transaction(|c| {
        assert_eq!(c.execute("UPDATE transcript_bodies SET plaintext=zeroblob(length(plaintext)) WHERE ordinal IN (SELECT ordinal FROM file_book_offers WHERE file=?1)", [job.file.as_bytes().as_slice()])?,1);
        Ok(())
    }).unwrap();
    assert!(
        node.group_file_custody_with_attempt(&job, Some(&attempt))
            .is_err()
    );
}

#[tokio::test]
async fn group_file_warm_offer_rechecks_both_local_marks_in_one_read() {
    use crate::storage::database::observations::READ_GUARDS;
    for recall in [false, true] {
        let fixture = queued_fixture().await;
        let node = &fixture.node;
        let job = node
            .group_file_delivery
            .jobs
            .lock()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .clone();
        assert!(settle_job(node, &job));
        let attempt = AttemptOffer::default();
        assert!(node.group_file_custody_current(&job, &attempt));
        let other = ConversationId::new([0x91; 32]);
        let mark = |host| {
            if recall {
                node.recalls
                    .lock()
                    .unwrap()
                    .record(host, job.manifest, 42)
                    .unwrap();
            } else {
                node.account_suppression
                    .lock()
                    .unwrap()
                    .suppress(host, job.manifest)
                    .unwrap();
            }
        };
        mark(other);
        let guards = READ_GUARDS.get();
        assert!(
            !node
                .file_offer_withdrawn(job.channel, job.manifest)
                .unwrap()
        );
        assert_eq!(READ_GUARDS.get() - guards, 1);
        let guards = READ_GUARDS.get();
        assert!(
            node.visible_group_file_offer(job.channel, job.manifest, |_| false)
                .unwrap()
                .is_some()
        );
        assert_eq!(READ_GUARDS.get() - guards, 1);
        assert!(node.group_file_custody_current(&job, &attempt));
        mark(job.channel);
        let states = node.channel_checkpoints.state_hydrations();
        let guards = READ_GUARDS.get();
        assert!(
            node.visible_group_file_offer(job.channel, job.manifest, |_| panic!(
                "unexpected projection capture"
            ))
            .unwrap()
            .is_none()
        );
        assert_eq!(READ_GUARDS.get() - guards, 1);
        assert_eq!(node.channel_checkpoints.state_hydrations(), states);
        assert!(
            node.file_offer_withdrawn(job.channel, job.manifest)
                .unwrap()
        );
        assert!(!node.group_file_custody_current(&job, &attempt));
    }
}
