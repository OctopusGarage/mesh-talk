use super::*;

#[test]
fn paid_pair_credit_is_spent_after_prefix_and_original_resume_without_followup_renewal() {
    use crate::node::account_documents::{AccountDocumentKey, sync::DocumentSyncCursor as Cursor};
    let background: DocumentCheckpoint =
        Cursor::control_test_page(Some(AccountDocumentKey::GroupLegacyOperation {
            channel: "4".repeat(64),
            source_device: "1".repeat(32),
        }))
        .into();
    let foreground: DocumentCheckpoint =
        Cursor::control_test_page(Some(AccountDocumentKey::GroupOperation {
            channel: "2".repeat(64),
            source_device: "1".repeat(32),
        }))
        .into();
    let mut pair = ControlComparisonPair::new(background.clone(), ControlDemand::new(), None);
    // A foreground continuation can have resumed=true in the dispatch
    // trace. It must not authorize the parked background fixture gate.
    assert!(!paid_control_resume_for_test(Some(&pair), true));
    assert!(!paid_control_resume_for_test(None, true));
    let mut unpaid: DocumentCheckpoint = Cursor::control().into();
    assert!(!pair.finish_page(&mut unpaid));
    assert!(
        pair.prefix_turn_owed(),
        "a failed/admission-deferred prefix did not pay a page"
    );
    let mut current = foreground.clone();
    assert!(!pair.finish_page(&mut current));
    assert_eq!(
        current, background,
        "the exact interrupted checkpoint owns the next protected turn"
    );
    assert!(pair.resume_turn_owed());
    assert!(paid_control_resume_for_test(Some(&pair), true));
    assert!(!paid_control_resume_for_test(Some(&pair), false));
    assert!(!pair.finish_page(&mut unpaid));
    assert!(
        pair.resume_turn_owed(),
        "a failed resume cannot consume its credit"
    );
    current = Cursor::control_test_page(None).into();
    assert!(!pair.finish_page(&mut current));
    assert_eq!(
        current, foreground,
        "paying the resume must retain the still-partial foreground"
    );
    assert!(pair.foreground && !pair.current_turn_owed());
    assert!(
        control_queue_priority(false, false, false, Some(0))
            < control_queue_priority(
                false,
                pair.prefix_turn_owed(),
                pair.resume_turn_owed(),
                None
            ),
        "a fresh authenticated sender precedes unrelated work after both initial credits are paid"
    );
    let hint = wake::ControlWakeHint::test_token(
        crate::identity::device::DeviceIdentity::generate().public(),
        [9; 16],
        1,
    );
    pair.observe(ControlDemand::new(), Some(&hint));
    current = Cursor::control_test_page(None).into();
    assert!(!pair.finish_page(&mut current));
    assert!(
        !pair.current_turn_owed(),
        "coalesced publication followups never renew global priority"
    );
}

#[test]
fn completed_parked_control_needs_no_resume_credit() {
    use crate::node::account_documents::{AccountDocumentKey, sync::DocumentSyncCursor as Cursor};
    let background = Cursor::control_test_page(None).into();
    let mut current = Cursor::control_test_page(Some(AccountDocumentKey::GroupOperation {
        channel: "2".repeat(64),
        source_device: "1".repeat(32),
    }))
    .into();
    let mut pair = ControlComparisonPair::new(background, ControlDemand::new(), None);
    assert!(pair.prefix_turn_owed());
    assert!(!pair.finish_page(&mut current));
    assert!(
        !pair.current_turn_owed(),
        "an already completed parked scope has no interrupted page to repay"
    );
}

#[test]
fn paired_control_pages_preserve_both_partial_checkpoints_and_alternate() {
    use crate::node::account_documents::{AccountDocumentKey, sync::DocumentSyncCursor as Cursor};
    let key = |value: u8| AccountDocumentKey::GroupOperation {
        channel: hex::encode([value; 32]),
        source_device: "01".repeat(16),
    };
    let mut background: DocumentCheckpoint = Cursor::control_test_page(Some(key(8))).into();
    background.retry_at = Some(std::time::Instant::now() + Duration::from_secs(5));
    background.start_control_comparison(&ControlDemand::new(), None);
    let original = background.clone();
    let mut pair = ControlComparisonPair::new(background, ControlDemand::new(), None);
    let mut current: DocumentCheckpoint = Cursor::control_test_page(Some(key(2))).into();
    let demand = ControlDemand::from([crate::node::AccountGroupOperationId::from_hex(
        &hex::encode([1; 32]),
    )
    .unwrap()]);
    current.start_control_comparison(&demand, None);
    let foreground = current.clone();
    assert!(!pair.finish_page(&mut current));
    assert!(!pair.foreground);
    assert_eq!(
        current, original,
        "background resumes its exact original key/digests/retry"
    );
    assert_eq!(
        pair.parked, foreground,
        "foreground continuation is retained independently"
    );
    assert_eq!(pair.deadline(Some(&current)), original.retry_at);
    let background = current.clone();
    assert!(!pair.finish_page(&mut current));
    assert!(pair.foreground);
    assert_eq!(current, foreground);
    assert_eq!(pair.parked, background);
    assert_eq!(
        pair.status(&current, DeviceSyncPolicy::default()).0,
        SyncPhase::CatchingUp
    );
    current = Cursor::control_test_page(None).into();
    assert!(!pair.finish_page(&mut current));
    assert!(!pair.foreground);
    current = Cursor::control_test_page(None).into();
    assert!(pair.finish_page(&mut current));
    assert!(current.control_comparison_complete());
}

#[test]
fn paired_control_new_publication_reuses_completed_background_without_dropping_partial_foreground()
{
    use crate::node::account_documents::{AccountDocumentKey, sync::DocumentSyncCursor as Cursor};
    let key = AccountDocumentKey::GroupOperation {
        channel: "08".repeat(32),
        source_device: "01".repeat(16),
    };
    let first = crate::node::AccountGroupOperationId::from_hex(&hex::encode([1; 32])).unwrap();
    let requests = ControlDemand::from([first]);
    let mut background: DocumentCheckpoint = Cursor::control_test_page(Some(key.clone())).into();
    background.start_control_comparison(&requests, None);
    let mut pair = ControlComparisonPair::new(background, requests.clone(), None);
    let mut foreground: DocumentCheckpoint = Cursor::control_test_page(Some(key)).into();
    foreground.start_control_comparison(&requests, None);
    foreground.retry_at = Some(std::time::Instant::now() + Duration::from_secs(10));
    let original_foreground = foreground.clone();
    assert!(!pair.finish_page(&mut foreground));
    assert!(!pair.foreground);
    foreground.cursor = Cursor::control_test_page(None);
    foreground.retry_at = Some(std::time::Instant::now() + Duration::from_secs(5));
    let public = PublicIdentity {
        ed25519_pub: [3; 32],
        x25519_pub: [4; 32],
    };
    let token = wake::ControlWakeHint::test_token(public, [1; 16], 3);
    pair.observe(requests, Some(&token));
    assert!(pair.followup);
    let mut expected_fresh = foreground.clone();
    assert!(expected_fresh.begin_refresh());
    assert!(!pair.finish_page(&mut foreground));
    assert_eq!(
        foreground, expected_fresh,
        "new publication must use the completed slot for a fresh prefix before the obsolete foreground suffix"
    );
    assert!(pair.foreground && !foreground.control_comparison_complete());
    assert_eq!(
        pair.parked, original_foreground,
        "unfinished foreground checkpoint must become the exact parked background"
    );
    assert_eq!(
        pair.deadline(Some(&foreground)),
        original_foreground.retry_at
    );
    assert!(foreground.control_start.is_none());
    assert!(!pair.followup);
    foreground.cursor = Cursor::control_test_page(None);
    assert!(!pair.finish_page(&mut foreground));
    assert!(!pair.foreground);
    assert_eq!(
        foreground, original_foreground,
        "new prefix pays one protected old page before its next continuation"
    );
    foreground.cursor = Cursor::control_test_page(None);
    assert!(pair.finish_page(&mut foreground));
    assert!(foreground.up_to_date);
}

#[test]
fn paired_control_recycles_parked_completed_background_only_for_genuine_followup() {
    use crate::node::account_documents::{AccountDocumentKey, sync::DocumentSyncCursor as Cursor};
    let first = crate::node::AccountGroupOperationId::from_hex(&hex::encode([1; 32])).unwrap();
    let second = crate::node::AccountGroupOperationId::from_hex(&hex::encode([2; 32])).unwrap();
    let requests = ControlDemand::from([first]);
    let mut background: DocumentCheckpoint = Cursor::control_test_page(None).into();
    background.start_control_comparison(&ControlDemand::new(), None);
    background.retry_at = Some(std::time::Instant::now() + Duration::from_secs(10));
    let mut expected = background.clone();
    assert!(expected.begin_refresh());
    let mut pair = ControlComparisonPair::new(background, requests.clone(), None);
    let mut foreground: DocumentCheckpoint =
        Cursor::control_test_page(Some(AccountDocumentKey::GroupOperation {
            channel: "08".repeat(32),
            source_device: "01".repeat(16),
        }))
        .into();
    foreground.start_control_comparison(&requests, None);
    foreground.retry_at = Some(std::time::Instant::now() + Duration::from_secs(5));
    let saved = foreground.clone();
    for _ in 0..64 {
        pair.observe(requests.clone(), None);
    }
    assert!(!pair.finish_page(&mut foreground));
    assert_eq!(
        foreground, saved,
        "unchanged demand cannot discard or rotate a partial foreground"
    );
    pair.observe(ControlDemand::from([first, second]), None);
    assert!(!pair.finish_page(&mut foreground));
    assert_eq!(
        foreground, expected,
        "completed parked slot becomes the fresh foreground"
    );
    assert!(pair.foreground && !pair.followup);
    assert_eq!(pair.parked, saved);
    assert_eq!(pair.deadline(Some(&foreground)), expected.retry_at);
}

#[test]
fn paired_control_deferral_keeps_owner_and_waits_for_both_retry_deadlines() {
    use crate::node::account_documents::sync::DocumentSyncCursor as Cursor;
    let mut background: DocumentCheckpoint = Cursor::control().into();
    background.retry_at = Some(std::time::Instant::now() + Duration::from_secs(5));
    let saved = background.clone();
    let mut current = background.fresh_control_comparison();
    current.retry_at = Some(std::time::Instant::now() + Duration::from_secs(10));
    let latest = current.retry_at;
    let mut pair = ControlComparisonPair::new(background, ControlDemand::new(), None);
    assert!(
        !pair.finish_page(&mut current),
        "no validated page means no fairness turn paid"
    );
    assert!(pair.foreground);
    assert_eq!(pair.parked, saved);
    assert_eq!(pair.deadline(Some(&current)), latest);
    assert_eq!(
        pair.parked.retry_at, saved.retry_at,
        "shared readiness never overwrites exact parked retry"
    );
}

#[test]
fn paired_control_followup_requires_a_new_admitted_operation_or_wake_token() {
    use crate::node::account_documents::{AccountDocumentKey, sync::DocumentSyncCursor as Cursor};
    let partial = AccountDocumentKey::GroupOperation {
        channel: "08".repeat(32),
        source_device: "01".repeat(16),
    };
    let first = crate::node::AccountGroupOperationId::from_hex(&hex::encode([1; 32])).unwrap();
    let second = crate::node::AccountGroupOperationId::from_hex(&hex::encode([2; 32])).unwrap();
    let initial = ControlDemand::from([first]);
    let mut pair = ControlComparisonPair::new(
        Cursor::control_test_page(Some(partial)).into(),
        initial.clone(),
        None,
    );
    let mut current = Cursor::control_test_page(None).into();
    for _ in 0..64 {
        pair.observe(initial.clone(), None);
    }
    assert!(
        !pair.followup,
        "polls and unchanged operation IDs do not rearm completed foreground"
    );
    assert!(!pair.finish_page(&mut current));
    assert!(
        !pair.foreground,
        "one background page is owed after foreground completion"
    );
    pair.observe(ControlDemand::from([first, second]), None);
    assert!(pair.followup);
    let background = current.clone();
    assert!(!pair.finish_page(&mut current));
    assert!(pair.foreground && !current.control_comparison_complete());
    assert_eq!(pair.parked, background);
    assert!(!pair.followup);
    for _ in 0..64 {
        pair.observe(ControlDemand::from([first, second]), None);
    }
    assert!(
        !pair.followup,
        "the same admitted request cannot create a third comparison"
    );
    for value in 3..=2048u64 {
        pair.observe(ControlDemand::new(), None);
        let mut bytes = [0; 32];
        bytes[..8].copy_from_slice(&value.to_be_bytes());
        let id = crate::node::AccountGroupOperationId::from_hex(&hex::encode(bytes)).unwrap();
        pair.observe(ControlDemand::from([id]), None);
        assert_eq!(
            pair.local_requests.len(),
            1,
            "terminal/new admission cycles retain only the current bounded journal snapshot"
        );
    }
    let peer = PublicIdentity {
        ed25519_pub: [3; 32],
        x25519_pub: [4; 32],
    };
    let old = wake::ControlWakeHint::test_token(peer.clone(), [1; 16], 2);
    pair.wake = Some(old.clone());
    pair.followup = false;
    let ids = pair.local_requests.clone();
    for _ in 0..64 {
        pair.observe(ids.clone(), Some(&old));
    }
    assert!(
        !pair.followup,
        "an identical authenticated wake token cannot rearm foreground"
    );
    let newer = wake::ControlWakeHint::test_token(peer, [1; 16], 3);
    pair.observe(ids.clone(), Some(&newer));
    assert!(
        pair.followup,
        "a genuinely newer publication coalesces one follow-up"
    );
    pair.followup = false;
    for _ in 0..64 {
        pair.observe(ids.clone(), Some(&newer));
    }
    assert!(!pair.followup, "the consumed token cannot repeatedly rearm");
}

#[test]
fn restored_comparison_repays_the_exact_interrupted_page_through_dispatch() {
    use crate::node::account_documents::{AccountDocumentKey, sync::DocumentSyncCursor as Cursor};
    let public = PublicIdentity {
        ed25519_pub: [3; 32],
        x25519_pub: [4; 32],
    };
    let key = DocumentPeer::new(&public, DocumentLane::Control);
    let requests = HashMap::new();
    let inputs = ControlInputs::new(&requests, &[]);
    let mut comparisons = DocumentComparisons::default();
    let mut original = comparisons.dispatch(&key, &inputs);
    original.cursor = Cursor::control_test_page(Some(AccountDocumentKey::GroupOperation {
        channel: "08".repeat(32),
        source_device: "01".repeat(16),
    }));
    assert!(
        comparisons
            .restore(
                &key,
                original.clone(),
                Some(&inputs),
                DeviceSyncPolicy::default
            )
            .is_some()
    );
    assert_eq!(comparisons.credit(&key), Some(ControlPairCredit::Prefix));
    let mut foreground = comparisons.dispatch(&key, &inputs);
    foreground.cursor = Cursor::control_test_page(None);
    let next = comparisons.finish(&key, foreground, None, DeviceSyncPolicy::default());
    assert!(next.continuation);
    assert!(comparisons.paid_resume(&key, true));
    assert!(
        !comparisons.resume_pending(&key),
        "only the pair owns the next credit"
    );
    assert_eq!(comparisons.dispatch(&key, &inputs), original);
}

#[test]
fn interrupted_control_keeps_resume_priority_only_through_local_deferral() {
    use crate::node::account_documents::sync::DocumentSyncCursor as Cursor;
    let public = PublicIdentity {
        ed25519_pub: [3; 32],
        x25519_pub: [4; 32],
    };
    let key = DocumentPeer::new(&public, DocumentLane::Control);
    let requests = HashMap::new();
    let inputs = ControlInputs::new(&requests, &[]);
    let mut comparisons = DocumentComparisons::default();
    let original = comparisons.dispatch(&key, &inputs);
    assert!(!comparisons.resume_pending(&key));
    assert!(
        comparisons
            .restore(&key, original, None, DeviceSyncPolicy::default)
            .is_none()
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut state = comparisons.dispatch(&key, &inputs);
    assert!(comparisons.resume_pending(&key));
    state.cursor = Cursor::control_test_deferral(deadline);
    assert!(
        comparisons
            .finish(&key, state, None, DeviceSyncPolicy::default())
            .continuation
    );
    assert_eq!(comparisons.deadline(&key), Some(deadline));
    assert!(comparisons.resume_pending(&key));
    let mut retry = comparisons.dispatch(&key, &inputs);
    retry.cursor = Cursor::control_test_page(None);
    comparisons.finish(&key, retry, None, DeviceSyncPolicy::default());
    assert!(!comparisons.resume_pending(&key));
    let next = comparisons.dispatch(&key, &inputs);
    comparisons.restore(&key, next, None, DeviceSyncPolicy::default);
    let mut failed = comparisons.dispatch(&key, &inputs);
    failed.cursor = Cursor::control_test_timeout(std::time::Instant::now());
    comparisons.finish(&key, failed, None, DeviceSyncPolicy::default());
    assert!(
        !comparisons.resume_pending(&key),
        "remote errors cannot renew priority"
    );
    let next = comparisons.dispatch(&key, &inputs);
    comparisons.restore(&key, next, None, DeviceSyncPolicy::default);
    assert!(comparisons.resume_pending(&key));
    comparisons.retain(&HashSet::new());
    assert!(!comparisons.resume_pending(&key));
}

#[test]
fn removing_one_control_peer_clears_only_its_deferred_resume() {
    use crate::node::account_documents::sync::DocumentSyncCursor as Cursor;
    let [removed, retained] = [1, 2].map(|id| {
        DocumentPeer::new(
            &PublicIdentity {
                ed25519_pub: [id; 32],
                x25519_pub: [id + 2; 32],
            },
            DocumentLane::Control,
        )
    });
    let requests = HashMap::new();
    let inputs = ControlInputs::new(&requests, &[]);
    let mut comparisons = DocumentComparisons::default();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    for key in [&removed, &retained] {
        let state = comparisons.dispatch(key, &inputs);
        comparisons.restore(key, state, None, DeviceSyncPolicy::default);
        let mut resume = comparisons.dispatch(key, &inputs);
        resume.cursor = Cursor::control_test_deferral(deadline);
        comparisons.finish(key, resume, None, DeviceSyncPolicy::default());
        assert!(comparisons.resume_pending(key));
        assert_eq!(comparisons.deadline(key), Some(deadline));
    }

    comparisons.remove(&removed);
    assert!(!comparisons.resume_pending(&removed));
    assert_eq!(comparisons.deadline(&removed), None);
    assert!(comparisons.resume_pending(&retained));
    assert_eq!(comparisons.deadline(&retained), Some(deadline));
}

// Model a cross-peer Wake interrupting an actual unpaired read. The input
// hint is consumed at dispatch, before the worker can report local pressure.
fn interrupted_by_wake() -> (DocumentComparisons, DocumentPeer, DocumentPeer) {
    let [a, b] = [1, 2].map(|id| {
        DocumentPeer::new(
            &PublicIdentity {
                ed25519_pub: [id; 32],
                x25519_pub: [id + 2; 32],
            },
            DocumentLane::Control,
        )
    });
    let requests = HashMap::new();
    let mut comparisons = DocumentComparisons::default();
    let original = comparisons.dispatch(&a, &ControlInputs::new(&requests, &[]));
    comparisons.replace_for_wake(b.identity(), &a);
    comparisons.restore(&a, original, None, DeviceSyncPolicy::default);
    (comparisons, a, b)
}

#[test]
fn deferred_wake_replacement_precedes_only_its_interrupted_peer_on_the_first_retry() {
    use crate::node::account_documents::sync::DocumentSyncCursor as Cursor;
    let (mut comparisons, a, b) = interrupted_by_wake();
    let requests = HashMap::new();
    let hint = wake::ControlWakeHint::test_token(b.public(), [1; 16], 3);
    let mut replacement = comparisons.dispatch(&b, &ControlInputs::new(&requests, &[hint]));
    assert!(comparisons.replacement_pending(&b));
    let now = std::time::Instant::now();
    let first = now + Duration::from_millis(250);
    replacement.cursor = Cursor::control_test_deferral(first);
    assert!(
        comparisons
            .finish(&b, replacement, None, DeviceSyncPolicy::default())
            .continuation
    );

    let unselected = HashSet::new();
    let deadline = |key| comparisons.dispatch_deadline(key, &unselected);
    assert_eq!(deadline(&a), Some(first));
    assert_eq!(deadline(&b), Some(first));
    assert!(comparisons.resume_pending(&a));
    assert!(comparisons.replacement_pending(&b));
    assert!(
        comparisons.control_priority(&b, false, None)
            < comparisons.control_priority(&a, false, None)
    );
    assert!(
        comparisons.control_priority(&a, true, None)
            < comparisons.control_priority(&b, false, None)
    );
    assert_eq!(
        comparisons.dispatch_deadline(&a, &HashSet::from([a.identity()])),
        None
    );
    let mut other = a.clone();
    other.x25519_pub[0] ^= 1;
    comparisons.restore(
        &other,
        Cursor::control().into(),
        None,
        DeviceSyncPolicy::default,
    );
    assert_eq!(comparisons.dispatch_deadline(&other, &unselected), None);

    // A later deferral may keep B protected but cannot hold A for five seconds.
    let inputs = ControlInputs::new(&requests, &[]);
    let mut retry = comparisons.dispatch(&b, &inputs);
    assert!(comparisons.replacement_pending(&b));
    let later = first + Duration::from_secs(5);
    retry.cursor = Cursor::control_test_deferral(later);
    comparisons.finish(&b, retry, None, DeviceSyncPolicy::default());
    assert_eq!(comparisons.dispatch_deadline(&b, &unselected), Some(later));
    assert!(
        comparisons
            .dispatch_deadline(&a, &unselected)
            .is_none_or(|at| at <= first)
    );
    let mut admitted = comparisons.dispatch(&b, &inputs);
    admitted.cursor = Cursor::control_test_page(None);
    comparisons.finish(&b, admitted, None, DeviceSyncPolicy::default());
    assert!(!comparisons.replacement_pending(&b));
    assert_eq!(comparisons.dispatch_deadline(&a, &unselected), None);
}

#[test]
fn wake_replacement_retires_on_remote_failure_or_identity_loss() {
    use crate::node::account_documents::sync::DocumentSyncCursor as Cursor;
    let (mut comparisons, a, b) = interrupted_by_wake();
    let mut remote = comparisons.dispatch(&b, &ControlInputs::new(&HashMap::new(), &[]));
    remote.cursor = Cursor::control_test_timeout(std::time::Instant::now());
    comparisons.finish(&b, remote, None, DeviceSyncPolicy::default());
    assert!(!comparisons.replacement_pending(&b));
    assert!(comparisons.deadline(&b).is_some());
    assert_eq!(comparisons.dispatch_deadline(&a, &HashSet::new()), None);

    for lose_sender in [true, false] {
        let (mut comparisons, a, b) = interrupted_by_wake();
        let lost = if lose_sender { &b } else { &a };
        comparisons.remove(&DocumentPeer::new(&lost.public(), DocumentLane::Directory));
        assert!(comparisons.replacement_pending(&b));
        comparisons.remove(lost);
        assert!(!comparisons.replacement_pending(&b));

        let (mut comparisons, a, b) = interrupted_by_wake();
        let retained = if lose_sender { &a } else { &b };
        comparisons.retain(&HashSet::from([retained.identity()]));
        assert!(!comparisons.replacement_pending(&b));
    }
}

#[tokio::test]
async fn queued_wake_revisits_an_earlier_document_after_local_deferral() {
    use crate::node::{
        account_documents::{AccountDocumentKey, DocumentConversation},
        account_sync::selection_tests::{sibling_nodes, sibling_peer},
    };
    use tokio::net::TcpListener;

    let (_dir, source, receiver) = sibling_nodes();
    let inbound = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let reverse = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = sibling_peer(&receiver, &source, inbound.local_addr().unwrap());
    let target = sibling_peer(&source, &receiver, reverse.local_addr().unwrap());
    let mut servers = tokio::task::JoinSet::new();
    servers.spawn(source.clone().run_inbound_connections_for_test(inbound));
    servers.spawn(receiver.clone().run_inbound_connections_for_test(reverse));

    // Compare Draft, then make the next page release its worker without
    // exchanging bytes. No periodic repair or other publisher can intervene.
    let key = DocumentPeer::new(&peer.public, DocumentLane::Optional);
    let mut comparisons = DocumentComparisons::default();
    let requests = HashMap::new();
    let inputs = ControlInputs::new(&requests, &[]);
    let policy = receiver.device_sync_policy();
    let mut page = comparisons.dispatch(&key, &inputs);
    page.pull_page(&receiver, &peer).await.unwrap();
    assert!(comparisons.finish(&key, page, None, policy).continuation);
    receiver.sessions.clear();
    let held: Vec<_> = (0..4)
        .map(|_| receiver.sessions.peer_socket(&peer.public, false).unwrap())
        .collect();
    let mut page = comparisons.dispatch(&key, &inputs);
    let busy = page.pull_page(&receiver, &peer).await.unwrap_err();
    assert!(local_sync_capacity_busy(&busy));
    let saved = page.clone();
    let retry = page.retry_at.unwrap();
    assert!(comparisons.finish(&key, page, None, policy).continuation);
    let mut queue = std::collections::VecDeque::from([(key.clone(), peer.clone())]);
    drop(held);

    let draft = AccountDocumentKey::Draft {
        conversation: DocumentConversation::Account("a".repeat(32)),
    };
    let head = source
        .put_account_document_if(draft.clone(), b"newer".to_vec(), None, |commit| commit())
        .unwrap();
    receiver.take_sibling_pull_requests();
    let (_, revision) = source.account_wake_token_for_test();
    source.send_account_wake(&target, revision).await.unwrap();
    let directed = receiver.take_sibling_pull_requests();
    assert!(directed.contains(&key.identity()));
    assert!(receiver.account_document_meta(&draft).is_none());
    let active = HashSet::new();
    let route = || -> Option<PeerRecord> { panic!("a queued page already has an admitted route") };
    comparisons.enqueue_refresh(key.clone(), &active, &mut queue, false, route);
    assert!(!comparisons.refreshes.contains(&key));
    for _ in 0..3 {
        comparisons.enqueue_refresh(
            key.clone(),
            &active,
            &mut queue,
            directed.contains(&key.identity()),
            route,
        );
    }
    assert_eq!(queue.len(), 1);
    assert_eq!(comparisons.queued[&key], saved);
    assert_eq!(comparisons.deadline(&key), Some(retry));

    tokio::time::sleep_until(retry.into()).await;
    let mut passes = 0;
    let mut pages = 0;
    while let Some((key, peer)) = queue.pop_front() {
        pages += 1;
        assert!(pages <= 32, "two small document sweeps must finish");
        let mut page = comparisons.dispatch(&key, &inputs);
        page.pull_page(&receiver, &peer).await.unwrap();
        if !page.pending {
            passes += 1;
            assert!(passes <= 2, "repeated demand must coalesce");
        }
        if comparisons.finish(&key, page, None, policy).continuation {
            queue.push_back((key, peer));
        }
    }
    servers.shutdown().await;
    assert_eq!(
        receiver.account_document_meta(&draft),
        Some(head),
        "acknowledged publication behind the queued cursor was lost"
    );
    assert_eq!(
        receiver
            .account_document(&draft)
            .unwrap()
            .unwrap()
            .payload(),
        b"newer"
    );
    assert_eq!(passes, 2, "one original sweep and one fresh follow-up");
}

#[test]
fn parked_control_failure_is_visible_while_foreground_is_healthy() {
    use crate::node::account_documents::sync::DocumentSyncCursor as Cursor;
    let current: DocumentCheckpoint = Cursor::control().into();
    let failed = Cursor::control_test_timeout(std::time::Instant::now()).into();
    let pair = ControlComparisonPair::new(failed, ControlDemand::new(), None);
    let (phase, error, _) = pair.status(&current, DeviceSyncPolicy::default());
    assert_eq!(phase, SyncPhase::Error);
    assert!(error.is_some());
}
