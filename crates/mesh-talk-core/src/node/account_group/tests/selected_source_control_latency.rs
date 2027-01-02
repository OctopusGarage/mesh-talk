//! Explicit control receipts must not wait behind a held account directory page.
use super::*;
use crate::node::account_sync_wire::AccountHistoryFrame;
use std::time::Duration;
use tokio::sync::{Semaphore, oneshot};

struct ReleaseDirectoryOnDrop(Arc<Semaphore>);
impl Drop for ReleaseDirectoryOnDrop {
    fn drop(&mut self) {
        self.0.close();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_source_receipt_overtakes_another_siblings_held_control_over_noise() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    let other = node(&dir.path().join("other"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    let genesis = Event::new(
        &owner.identity,
        new_channel_id(),
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Before directory hold".into(),
            members: vec![owner.identity.public(), external.identity.public()],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    let group = genesis.conversation_id;
    let pending = DeviceIdentity::generate();
    let invitation = Event::new(
        &owner.identity,
        group,
        2,
        vec![genesis.id],
        2,
        2,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Before directory hold".into(),
            members: vec![
                owner.identity.public(),
                external.identity.public(),
                pending.public(),
            ],
            epoch: 1,
            owner: owner.user_id(),
        }
        .encode_invitation(),
    );
    for target in [&owner, &external] {
        install(target, &genesis);
        // A real pending invitation keeps this an owner-signed legacy effect.
        install(target, &invitation);
    }
    link(&owner, &reference);
    link(&reference, &owner);
    for (left, right) in [
        (&owner, &other),
        (&other, &owner),
        (&reference, &other),
        (&other, &reference),
    ] {
        link(left, right);
    }
    let mut listeners = Vec::new();
    let mut addresses = Vec::new();
    for (name, target) in [
        ("owner", &owner),
        ("reference", &reference),
        ("external", &external),
        ("other", &other),
    ] {
        target
            .set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        configure(target, &dir.path().join(name), address.port());
        addresses.push(address);
        listeners.push((target.clone(), listener));
    }
    cache_selected_source_peers(&listeners).await;
    // The member proof is part of the signed Directory. A different discovery
    // name would replace it on first contact and change the Inventory head.
    let member_proof = configured_announcement(&external, addresses[2].port()).unwrap();
    assert!(
        owner.historical_author(&member_proof.ed25519_pub).as_ref() == Some(&member_proof),
        "the initial Inventory must use the proof presented by the external member"
    );
    // The first authenticated Directory read can precede the explicit role pull.
    let inventory_key = crate::node::AccountDocumentKey::GroupInventory {
        channel: hex::encode(group.as_bytes()),
        source_device: owner.user_id(),
    };
    owner.publish_account_group_access(&mut None);
    // Keep document keys, names and revisions out of captured test output.
    let inventory_named = |payload: &[u8], expected: &str| {
        let Ok(inventory) = serde_json::from_slice::<
            crate::node::account_documents::GroupInventoryReference,
        >(payload) else {
            panic!("the signed Inventory must decode");
        };
        inventory.name == expected
    };
    {
        let original =
            crate::node::account_documents::tests::group_inventory_source_document(&owner, group);
        assert!(
            original.meta.key == inventory_key,
            "the initial Inventory must belong to the expected owner and group"
        );
        assert!(
            inventory_named(original.payload(), "Before directory hold"),
            "the initial Inventory must contain the original name"
        );
    }

    // Observe both peers before any startup negotiation. The held response
    // below invalidates the unrelated peer's initial Control completion.
    let recovery = Arc::new(Mutex::new(SelectedPeerRecovery::default()));
    let pages = Arc::new(Mutex::new(ControlTestPages::default()));
    *reference.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let recovery = recovery.clone();
        let pages = pages.clone();
        let other_public = other.identity.public();
        let owner_public = owner.identity.public();
        move |peer, event| {
            let mut state = recovery.lock().unwrap();
            if peer == other_public {
                state.other.observe(&event, tokio::task::try_id());
                pages.lock().unwrap().observe(&event);
            } else if peer == owner_public {
                state.selected.observe(&event, tokio::task::try_id());
            }
        }
    }));
    let startup = super::message_action_reference::ColdReferencePair::install(&reference, &owner);
    let mut servers = tokio::task::JoinSet::new();
    for (target, listener) in listeners {
        servers.spawn(target.run_accept_loop(listener));
    }
    super::cold_account_control_setup(
        super::observe_account_fixture_condition(|| {
            startup.ready()
                && super::has_account_group_operation_support(
                    &reference,
                    &owner,
                    Some(AccountGroupOperationKind::Rename),
                )
                && super::has_account_group_operation_support(
                    &owner,
                    &reference,
                    Some(AccountGroupOperationKind::Rename),
                )
        }),
        async {
            super::message_action_reference::pull_reference_action_control(
                &reference,
                &owner,
                addresses[0],
                group,
            )
            .await;
        },
    )
    .await;
    drop(startup);
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Owner
    );
    assert!(reference.channel_members(group).is_empty());

    let inventory_matches = |name: &str| {
        let Ok(received) = reference.account_document(&inventory_key) else {
            panic!("the reference must be able to read its Inventory");
        };
        received.is_some_and(|document| {
            owner.account_document_meta(&inventory_key).as_ref() == Some(&document.meta)
                && inventory_named(document.payload(), name)
        })
    };
    // A Control role page alone says nothing about the owner's Inventory.
    // Request one receiver pull if startup has not already delivered it.
    if !inventory_matches("Before directory hold") {
        reference.request_sibling_pull_for_test(&owner.identity.public());
    }
    super::cold_account_setup(super::observe_account_fixture_condition(|| {
        inventory_matches("Before directory hold")
    }))
    .await
    .expect("the reference must receive the original owner Inventory before the hold");

    let release = Arc::new(Semaphore::new(0));
    let _release_on_drop = ReleaseDirectoryOnDrop(release.clone());
    let (arrived, held) = oneshot::channel();
    let arrived = Arc::new(Mutex::new(Some(arrived)));
    let checkpoints = Arc::new(Mutex::new(Vec::new()));
    let exact_reference = reference.identity.public();
    *other.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let recovery = recovery.clone();
        let release = release.clone();
        let checkpoints = checkpoints.clone();
        move |peer, frame| {
            let recovery = recovery.clone();
            let pages = pages.clone();
            let release = release.clone();
            let arrived = arrived.clone();
            let checkpoints = checkpoints.clone();
            let exact_reference = exact_reference.clone();
            Box::pin(async move {
                if peer != exact_reference {
                    return;
                }
                let AccountHistoryFrame::DocumentsRequest { body } = frame else {
                    return;
                };
                let request = crate::node::account_documents::wire::DocumentRequest::decode(&body)
                    .expect("authenticated request must decode");
                if request.domain == AccountDocumentDomain::GroupControl {
                    // A cancelled child's request can reach the server after
                    // retirement. Arm only on a live read, then compare the
                    // very next request even if its scope or cursor differs.
                    let signal = {
                        let mut checkpoints = checkpoints.lock().unwrap();
                        if checkpoints.len() == 2
                            || (checkpoints.is_empty()
                                && pages.lock().unwrap().live_request(&request).is_none())
                        {
                            return;
                        }
                        checkpoints.push((
                            request.version,
                            request.after,
                            request.known_digest,
                            request.operation.map(|probe| {
                                (
                                    probe.known_digest,
                                    probe.after.map(|after| {
                                        (after.channel, after.source_device, after.legacy_leave)
                                    }),
                                )
                            }),
                        ));
                        arrived.lock().unwrap().take()
                    };
                    if let Some(signal) = signal {
                        recovery.lock().unwrap().other.control_completed = false;
                        let _ = signal.send(());
                        // SessionReady was sent; hold only the unselected sibling control response.
                        let _ = release.acquire().await;
                    }
                }
            })
        }
    }));
    // Request the exact receiver-owned pull after installing the response hook.
    // A bare notification grants no refresh of an unchanged sibling.
    reference.request_sibling_pull_for_test(&other.identity.public());
    super::cold_account_setup(held)
        .await
        .expect("the reference must reach the unrelated authenticated Control response")
        .unwrap();

    let id = reference
        .new_account_group_operation_id(&account.account_id())
        .unwrap();
    reference
        .submit_account_group_operation_if(
            &account.account_id(),
            id,
            group,
            AccountGroupOperation::Rename {
                name: "After directory hold".into(),
            },
            |commit| commit(),
        )
        .unwrap();
    let converged = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let requester = reference
                .account_group_operation_status(&account.account_id(), id)
                .unwrap();
            let source = owner
                .account_group_operation_status(&account.account_id(), id)
                .unwrap();
            let external_received = external
                .channels
                .lock()
                .unwrap()
                .state(&group)
                .is_some_and(|state| state.name() == "After directory hold");
            if let (Some(requester), Some(source)) = (requester, source)
                && requester.phase == AccountGroupOperationPhase::Committed
                && source.phase == AccountGroupOperationPhase::Committed
                && external_received
            {
                break (requester, source);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let source_while_held = owner
        .account_group_operation_status(&account.account_id(), id)
        .unwrap();
    let reference_while_held = reference
        .account_group_operation_status(&account.account_id(), id)
        .unwrap();
    let external_while_held = external
        .log
        .lock()
        .unwrap()
        .events(&group)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == EventKind::ChannelRename)
        .collect::<Vec<_>>();
    // Always release, verify directory recovery and drain owned work before the
    // held-period assertion can fail. No direct pull or result adoption is used.
    release.close();
    let control_resumed = tokio::time::timeout(Duration::from_secs(8), async {
        while checkpoints.lock().unwrap().len() < 2
            || !recovery.lock().unwrap().other.control_completed
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    *other.account_session_test_hook.lock().unwrap() = None;
    let resumed = tokio::time::timeout(
        Duration::from_secs(8),
        super::observe_account_fixture_condition(|| {
            if !inventory_matches("After directory hold") {
                return false;
            }
            let statuses = reference.device_sync_status();
            let clean = |peer: &Node| {
                statuses.iter().any(|status| {
                    status.device_id == peer.user_id() && status.document_error.is_none()
                })
            };
            let health = (clean(&other), clean(&owner));
            recovery.lock().unwrap().settled(health.0, health.1)
        }),
    )
    .await;
    let recovery_snapshot = recovery.lock().unwrap().clone();
    let sync_snapshot = super::capture_account_sync_before_cleanup(&reference, async {
        for node in [&owner, &reference, &external, &other] {
            node.runtime_work.close();
        }
        servers.shutdown().await;
        for node in [&owner, &reference, &external, &other] {
            tokio::time::timeout(Duration::from_secs(5), node.runtime_work.drain())
                .await
                .expect("the released fixture must drain its owned work");
        }
    })
    .await;
    assert!(
        resumed.is_ok(),
        "Inventory and peer recovery must complete after the hold"
    );
    assert!(
        control_resumed.is_ok(),
        "unrelated sibling control must resume after the selected operation settles"
    );
    {
        let checkpoints = checkpoints.lock().unwrap();
        let [held, retry, ..] = checkpoints.as_slice() else {
            panic!("the held Control request must have a retry");
        };
        assert_eq!(held.0, retry.0, "preemption changed the Control version");
        assert!(held.1 == retry.1, "preemption changed the role cursor");
        assert!(held.2 == retry.2, "preemption changed the role digest");
        assert!(
            held.3 == retry.3,
            "preemption changed the operation digest or cursor"
        );
    }
    assert!(
        !recovery_snapshot.control_failed(),
        "recovery must not mask a failed Control page"
    );
    super::assert_no_account_document_errors(&sync_snapshot);
    assert!(
        source_while_held
            .as_ref()
            .is_some_and(|status| status.phase == AccountGroupOperationPhase::Committed),
        "the original owner must commit through the real request path while Inventory is held"
    );
    assert_eq!(external_while_held.len(), 1);
    let effect = &external_while_held[0];
    assert!(effect.verify_integrity() && effect.verify_signature());
    assert_eq!(
        effect.author.ed25519_pub(),
        &owner.identity.public().ed25519_pub
    );
    let (requester, source) = converged.unwrap_or_else(|_| {
        panic!("selected source receipt waited behind another sibling Control: requester={:?}, source={:?}, external_effects={}", reference_while_held.map(|status| status.phase), source_while_held.map(|status| status.phase), external_while_held.len())
    });
    assert_eq!(requester.committed_events, vec![effect.id]);
    assert_eq!(source.committed_events, requester.committed_events);
    assert!(reference.channel_members(group).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_source_cold_capability_setup_precedes_role_page_budget() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    link(&owner, &reference);
    link(&reference, &owner);
    let genesis = Event::new(
        &owner.identity,
        new_channel_id(),
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Cold capability fixture".into(),
            members: vec![owner.identity.public(), DeviceIdentity::generate().public()],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    install(&owner, &genesis);
    let group = genesis.conversation_id;
    let mut listeners = Vec::new();
    let mut addresses = Vec::new();
    for (name, node) in [("owner", &owner), ("reference", &reference)] {
        node.set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        configure(node, &dir.path().join(name), address.port());
        addresses.push(address);
        listeners.push((node.clone(), listener));
    }
    for (node, peer, address) in [
        (&reference, &owner, addresses[0]),
        (&owner, &reference, addresses[1]),
    ] {
        node.roster.lock().unwrap().update(
            &peer.signed_announce("Cold capability fixture", address.port()),
            address.ip(),
            &node.user_id(),
        );
    }
    let release = Arc::new(Semaphore::new(0));
    let _release_on_drop = ReleaseDirectoryOnDrop(release.clone());
    let (arrived, held) = oneshot::channel();
    let arrived = Arc::new(Mutex::new(Some(arrived)));
    *owner.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let release = release.clone();
        let exact_reference = reference.identity.public();
        move |peer, frame| {
            let release = release.clone();
            let arrived = arrived.clone();
            let exact_reference = exact_reference.clone();
            Box::pin(async move {
                if peer != exact_reference {
                    return;
                }
                let AccountHistoryFrame::DocumentsRequest { body } = frame else {
                    return;
                };
                let request = crate::node::account_documents::wire::DocumentRequest::decode(&body)
                    .expect("authenticated bootstrap request must decode");
                if request.domain == AccountDocumentDomain::GroupControl {
                    if let Some(signal) = arrived.lock().unwrap().take() {
                        let _ = signal.send(());
                    }
                    let _ = release.acquire().await;
                }
            })
        }
    }));
    let mut servers = tokio::task::JoinSet::new();
    servers.spawn({
        let release = release.clone();
        async move {
            super::cold_account_setup(held)
                .await
                .expect("the real first capability request must enter the cold hold")
                .unwrap();
            // Exceed the unchanged role-page budget while remaining inside the
            // cold preparation budget. No operation/preemption fault is added.
            tokio::time::sleep(Duration::from_secs(4)).await;
            release.close();
        }
    });
    for (node, listener) in listeners {
        servers.spawn(node.run_accept_loop(listener));
    }
    owner.publish_account_group_access(&mut None);
    let setup = tokio::spawn({
        let owner = owner.clone();
        let reference = reference.clone();
        let address = addresses[0];
        async move {
            super::cold_account_control_setup(
                super::observe_account_fixture_condition(|| {
                    super::has_account_group_operation_support(
                        &reference,
                        &owner,
                        Some(AccountGroupOperationKind::Rename),
                    ) && super::has_account_group_operation_support(
                        &owner,
                        &reference,
                        Some(AccountGroupOperationKind::Rename),
                    )
                }),
                super::message_action_reference::pull_reference_action_control(
                    &reference, &owner, address, group,
                ),
            )
            .await;
            assert_eq!(
                reference.account_group_access(group).unwrap().role,
                AccountGroupRole::Owner
            );
            assert!(reference.channel_members(group).is_empty());
        }
    });
    let completed = setup.await;
    release.close();
    *owner.account_session_test_hook.lock().unwrap() = None;
    for node in [&owner, &reference] {
        node.runtime_work.close();
    }
    servers.shutdown().await;
    for node in [&owner, &reference] {
        tokio::time::timeout(Duration::from_secs(5), node.runtime_work.drain())
            .await
            .expect("cold bootstrap must drain its owned work on success or failure");
    }
    assert!(
        completed.is_ok(),
        "cold setup must finish before the exact role-page barrier: {completed:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn account_fixture_health_snapshot_precedes_real_peer_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    link(&source, &reference);
    link(&reference, &source);
    let mut listeners = Vec::new();
    let mut addresses = Vec::new();
    for (name, node) in [("source", &source), ("reference", &reference)] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        configure(node, &dir.path().join(name), address.port());
        addresses.push(address);
        listeners.push(listener);
    }
    for (node, peer, address) in [
        (&reference, &source, addresses[0]),
        (&source, &reference, addresses[1]),
    ] {
        node.roster.lock().unwrap().update(
            &peer.signed_announce("Shutdown observation fixture", address.port()),
            address.ip(),
            &node.user_id(),
        );
    }
    let release = Arc::new(Semaphore::new(0));
    let _release_on_drop = ReleaseDirectoryOnDrop(release.clone());
    let (arrived, held) = oneshot::channel();
    let arrived = Arc::new(Mutex::new(Some(arrived)));
    *source.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let release = release.clone();
        let exact_reference = reference.identity.public();
        move |peer, frame| {
            let release = release.clone();
            let arrived = arrived.clone();
            let exact_reference = exact_reference.clone();
            Box::pin(async move {
                if peer != exact_reference {
                    return;
                }
                let AccountHistoryFrame::DocumentsRequest { body } = frame else {
                    return;
                };
                let request = crate::node::account_documents::wire::DocumentRequest::decode(&body)
                    .expect("the authenticated request must decode");
                if request.domain == AccountDocumentDomain::Draft {
                    if let Some(signal) = arrived.lock().unwrap().take() {
                        let _ = signal.send(());
                    }
                    // SessionReady is already on the real encrypted connection.
                    // Teardown, not a timer or an injected status, ends this read.
                    let _ = release.acquire().await;
                }
            })
        }
    }));
    // Linked devices have a status row even before a client has read SessionReady.
    // Bind the interrupted page to the actual child that acknowledged this Draft.
    let (ready, mut acknowledged) = mpsc::channel(1);
    let (failed, mut interrupted) = mpsc::channel(1);
    *reference.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let exact_source = source.identity.public();
        move |peer, event| {
            if peer != exact_source {
                return;
            }
            let has = |field| event.split_ascii_whitespace().any(|part| part == field);
            if event.starts_with("negotiation_end ")
                && has("domain=Some(Draft)")
                && has("outcome=ok")
            {
                let _ = ready.try_send(tokio::task::id());
            } else if event.starts_with("page_end ")
                && has("scope=Optional")
                && has("domain=Draft")
                && has("completed=false")
                && has("outcome=invalid_or_interrupted")
            {
                let _ = failed.try_send(tokio::task::id());
            }
        }
    }));
    // Only the reference pulls. Reverse startup exchanges compete for the same
    // admission slots and can give the peer an error before the intended close.
    let mut servers = tokio::task::JoinSet::new();
    let source_server = servers.spawn(
        source
            .clone()
            .run_inbound_connections_for_test(listeners.remove(0)),
    );
    servers.spawn(
        reference
            .clone()
            .run_inbound_connections_for_test(listeners.remove(0)),
    );
    servers.spawn(reference.clone().run_account_history_loop_with_tick(None));
    let reader = super::cold_account_setup(async {
        held.await.ok()?;
        acknowledged.recv().await
    })
    .await
    .ok()
    .flatten();
    let mut teardown_error = None;
    let snapshot = super::capture_account_sync_before_cleanup(&reference, async {
        // A page failure can precede publication of its aggregate status.
        let reading_at_shutdown = reader.is_some() && interrupted.is_empty();
        source.runtime_work.close();
        source_server.abort();
        match servers.join_next_with_id().await.unwrap() {
            Ok((id, ())) => assert_eq!(id, source_server.id()),
            Err(stopped) => {
                assert_eq!(stopped.id(), source_server.id());
                assert!(stopped.is_cancelled());
            }
        }
        if reading_at_shutdown {
            teardown_error = Some(
                super::cold_account_setup(async {
                    let failed_reader = interrupted.recv().await;
                    loop {
                        if let Some(status) =
                            reference.device_sync_status().into_iter().find(|status| {
                                status.device_id == source.user_id()
                                    && status.document_error.is_some()
                            })
                        {
                            break (failed_reader, status);
                        }
                        tokio::task::yield_now().await;
                    }
                })
                .await,
            );
        }
        reference.runtime_work.close();
        servers.shutdown().await;
        release.close();
        *source.account_session_test_hook.lock().unwrap() = None;
        *reference.account_client_test_hook.lock().unwrap() = None;
        for node in [&source, &reference] {
            tokio::time::timeout(Duration::from_secs(5), node.runtime_work.drain())
                .await
                .expect("the teardown probe must drain admitted work");
        }
    })
    .await;
    let (failed_reader, after) = teardown_error
        .expect("the acknowledged Draft read must still be live when shutdown starts")
        .expect("closing the real peer must publish a document failure");
    assert_eq!(
        failed_reader, reader,
        "shutdown must interrupt the acknowledged Draft read"
    );
    assert!(
        after.document_error.as_deref() == Some("account document exchange interrupted"),
        "closing the real peer must interrupt its document exchange"
    );
    assert!(
        snapshot
            .iter()
            .any(|status| status.device_id == source.user_id())
    );
    super::assert_no_account_document_errors(&snapshot);
}
