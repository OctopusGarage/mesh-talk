//! Ordinary account members use the same durable sender path as physical senders.
use super::*;
use crate::node::{AccountGroupStickerInput, AccountGroupTextInput, MessageProtection};

async fn account_operation_send_confirms_exact_custody(external_member: bool, backpressure: bool) {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let holder_account = if external_member {
        Account::generate()
    } else {
        Account::from_secret_bytes(account.secret_bytes())
    };
    let holder = node(&dir.path().join("holder"), &holder_account);
    if !external_member {
        source
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: holder.identity.public(),
                certificate: account.certify(&holder.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    for current in [&source, &holder] {
        current
            .set_device_sync_category(SyncCategory::History, false)
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    source.roster.lock().unwrap().update(
        &holder.signed_announce("Custody holder", address.port()),
        address.ip(),
        &source.user_id(),
    );
    holder.roster.lock().unwrap().update(
        &source.signed_announce("Custody source", 9),
        address.ip(),
        &holder.user_id(),
    );
    let server = tokio::spawn(holder.clone().run_accept_loop(listener));
    // Deliberately do not start the source runtime: the send fanout itself must
    // obtain the exact durable-have response, independently of periodic repair.
    let group = source
        .create_channel("Account send custody", vec![holder.identity.public()])
        .await
        .unwrap();
    let id = source
        .new_account_group_operation_id(&account.account_id())
        .unwrap();
    source
        .submit_account_group_text_if(
            &account.account_id(),
            id,
            group,
            AccountGroupTextInput {
                text: b"confirmed explicit account send".to_vec(),
                reply_to: None,
                expires_at_ms: None,
                protection: None,
            },
            |commit| commit(),
        )
        .unwrap();
    let mut workers = tokio::task::JoinSet::new();
    if backpressure {
        source.sessions.clear();
        let held = source
            .sessions
            .authentication_admission(source.peer_endpoint_key(address, &holder.identity.public()))
            .await
            .unwrap();
        let (started, first_fanout) = tokio::sync::oneshot::channel();
        *source.control_fanout_start_test_hook.lock().unwrap() = Some(Box::new(move || {
            let _ = started.send(());
        }));
        workers.spawn(source.clone().run_account_history_loop());
        tokio::time::timeout(std::time::Duration::from_secs(8), first_fanout)
            .await
            .unwrap()
            .unwrap();
        // Hold the exact gate beyond its two-second admission budget, then
        // release it. No second operation or generic recovery loop may help.
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        drop(held);
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let status = source
                    .account_group_operation_status(&account.account_id(), id)
                    .unwrap();
                if status.is_some_and(|status| {
                    status.phase == AccountGroupOperationPhase::Committed
                        && status.primary_event.is_some_and(|event| {
                            holder.log.lock().unwrap().get(&event).unwrap().is_some()
                                && source.channel_custody_count(group, event).unwrap()
                                    == Some(usize::from(external_member))
                        })
                }) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the original committed effect must retry after local admission clears");
    } else {
        workers.spawn(source.clone().run_account_history_loop());
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let status = source
                    .account_group_operation_status(&account.account_id(), id)
                    .unwrap();
                if status.is_some_and(|status| {
                    status.phase == AccountGroupOperationPhase::Committed
                        && status.primary_event.is_some_and(|event| {
                            holder.log.lock().unwrap().get(&event).unwrap().is_some()
                                && source.channel_custody_count(group, event).unwrap()
                                    == Some(usize::from(external_member))
                        })
                }) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the original account producer must finish its bounded fanout");
    }
    workers.abort_all();
    while let Some(result) = workers.join_next().await {
        if let Err(error) = result {
            assert!(error.is_cancelled());
        }
    }
    let status = source
        .account_group_operation_status(&account.account_id(), id)
        .unwrap()
        .unwrap();
    assert_eq!(status.phase, AccountGroupOperationPhase::Committed);
    let event = status
        .primary_event
        .expect("committed public message identity");
    assert!(
        holder.log.lock().unwrap().get(&event).unwrap().is_some(),
        "the explicit fanout must retain the exact original without source repair"
    );
    assert_eq!(
        source.channel_custody_count(group, event).unwrap(),
        Some(usize::from(external_member)),
        "the explicit send fanout confirms external durable custody and excludes own-account siblings"
    );
    // Durable custody precedes the receiver's bounded plaintext projection.
    // Only the holder runtime may finish it; the source worker stays stopped.
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            match holder.channel_history(group, 10) {
                Ok(rows) if rows.iter().any(|row| row.id == event) => break,
                Ok(_)
                | Err(crate::node::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {}
                Err(_) => panic!("member history query failed"),
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the member must project the exact account-operation message");
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn account_operation_send_fanout_confirms_external_member_custody() {
    account_operation_send_confirms_exact_custody(true, false).await;
}

#[tokio::test]
async fn account_operation_send_fanout_excludes_own_account_sibling_custody() {
    account_operation_send_confirms_exact_custody(false, false).await;
}

async fn assert_member_message(sticker: bool, protected: bool) {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let member = node(&dir.path().join("member"), &account);
    let genesis = legacy_group(&owner, &member);
    let group = genesis.conversation_id;
    install(&member, &genesis);
    assert_eq!(
        member.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
    let id = member
        .new_account_group_operation_id(&account.account_id())
        .unwrap();
    let text = AccountGroupTextInput {
        text: b"same account message".to_vec(),
        reply_to: None,
        expires_at_ms: None,
        protection: protected.then_some(MessageProtection::Click),
    };
    let sticker_input = AccountGroupStickerInput {
        sticker_id: "1f602".into(),
        fallback: "😂".as_bytes().to_vec(),
        expires_at_ms: None,
    };
    let submit = || {
        if sticker {
            member.submit_account_group_sticker_if(
                &account.account_id(),
                id,
                group,
                sticker_input.clone(),
                |commit| commit(),
            )
        } else {
            member.submit_account_group_text_if(
                &account.account_id(),
                id,
                group,
                text.clone(),
                |commit| commit(),
            )
        }
    };
    let admitted = submit().expect("an ordinary account member must admit its message");
    assert!(admitted.committed_events.is_empty());
    member.maintain_account_group_operations().await;
    let status = member
        .account_group_operation_status(&account.account_id(), id)
        .unwrap()
        .unwrap();
    assert_eq!(status.phase, AccountGroupOperationPhase::Committed);
    let effects: Vec<_> = member
        .log
        .lock()
        .unwrap()
        .events(&group)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == EventKind::Message)
        .collect();
    assert_eq!(effects.len(), 1);
    assert!(effects[0].verify_integrity() && effects[0].verify_signature());
    assert_eq!(
        effects[0].author.ed25519_pub(),
        &member.identity.public().ed25519_pub
    );
    assert!(status.committed_events.contains(&effects[0].id));
    assert_eq!(submit().unwrap(), status);
    member.maintain_account_group_operations().await;
    assert_eq!(
        member
            .log
            .lock()
            .unwrap()
            .events(&group)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == EventKind::Message)
            .count(),
        1
    );
    let sent = member
        .sentlog
        .lock()
        .unwrap()
        .entries(&group)
        .into_iter()
        .find(|entry| entry.seq == effects[0].seq);
    assert!(
        sent.is_some(),
        "the exact original plaintext sidecar must be durable"
    );
}

#[tokio::test]
async fn ordinary_member_text_uses_durable_account_sender() {
    assert_member_message(false, false).await;
}
#[tokio::test]
async fn ordinary_member_protected_text_retry_keeps_original_effect() {
    assert_member_message(false, true).await;
}
#[tokio::test]
async fn ordinary_member_sticker_uses_durable_account_sender() {
    assert_member_message(true, false).await;
}

/// Timeout diagnostics expose protocol stages only, never message or intent data.
pub(super) fn panic_account_send_timeout(
    source: &Node,
    reference: &Node,
    external: &Node,
    account: &Account,
    id: AccountGroupOperationId,
) -> ! {
    // Inspect durable bytes before the input adapter's current-binding filters.
    let raw_source = source
        .account_group_operation_status(&account.account_id(), id)
        .ok()
        .flatten();
    let group = raw_source.as_ref().map(|status| status.group).or_else(|| {
        reference
            .account_group_operation_status(&account.account_id(), id)
            .ok()
            .flatten()
            .map(|status| status.group)
    });
    let durable = |node: &Node| {
        let Some(group) = group else {
            return "no_group".to_owned();
        };
        let key = crate::node::AccountDocumentKey::GroupOperation {
            channel: hex::encode(group.as_bytes()),
            source_device: source.user_id(),
        };
        let meta = node.account_document_meta(&key).map(|meta| {
            (
                meta.revision,
                hex::encode(meta.content_hash),
                meta.content_len,
                meta.writer_device == source.user_id(),
            )
        });
        let document = node.account_document(&key);
        let read_failed = document.is_err();
        let frame = document.ok().flatten().and_then(|document| {
            crate::node::account_group::operations::wire::OperationFrame::decode(
                document.payload(),
                &account.public().ed25519_pub,
            )
        });
        let decoded = frame.is_some();
        let binding = frame.as_ref().map(|frame| {
            (
                frame.group == group,
                frame.proof.public() == source.identity.public(),
                node.account_group_binding_current(&frame.proof),
            )
        });
        let result = frame
            .as_ref()
            .and_then(|frame| {
                frame
                    .projection
                    .results
                    .iter()
                    .find(|result| result.reference.id == id)
            })
            .map(|result| (&result.status.phase, result.status.primary_event.is_some()));
        let request = frame.as_ref().is_some_and(|frame| {
            frame
                .projection
                .requests
                .iter()
                .any(|request| request.reference.id == id)
        });
        format!(
            "meta={meta:?} read_failed={read_failed} decoded={decoded} binding={binding:?} result={result:?} request={request} history={}",
            node.device_sync_policy().history
        )
    };
    let diagnostics = format!(
        "source_raw=[{}] reference_raw=[{}] reference_sync={:?}",
        durable(source),
        durable(reference),
        reference.device_sync_status()
    );
    let Ok(Some(status)) = source.account_group_operation_status(&account.account_id(), id) else {
        panic!("action timeout: selected source has not imported the request; {diagnostics}");
    };
    assert!(
        status.phase == AccountGroupOperationPhase::Committed,
        "action timeout: selected source has not committed the effect; {diagnostics}"
    );
    let Some(event) = status.primary_event else {
        panic!("action timeout: selected source has no original effect receipt; {diagnostics}");
    };
    assert!(
        external.log.lock().unwrap().get(&event).unwrap().is_some(),
        "action timeout: committed original effect has not reached the external member; {diagnostics}"
    );
    assert!(
        !reference
            .account_group_operation_inputs()
            .into_iter()
            .any(|(_, _, frame)| {
                frame.projection.results.iter().any(|result| {
                    result.reference.id == id
                        && result.status.phase == AccountGroupOperationPhase::Committed
                })
            }),
        "action timeout: committed source frame awaits private-copy adoption; {diagnostics}"
    );
    panic!(
        "action timeout: committed source frame has not reached the reference device; {diagnostics}"
    )
}

async fn reference_member_send_fixture(fail_receive: bool, held_cold_control: bool) {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("offline_owner"), &Account::generate());
    let source = node(&dir.path().join("source"), &account);
    let reference = node(&dir.path().join("reference"), &account);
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
            name: "Member send fixture".into(),
            members: vec![
                owner.identity.public(),
                source.identity.public(),
                external.identity.public(),
            ],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    let group = genesis.conversation_id;
    install(&source, &genesis);
    install(&external, &genesis);
    link(&source, &reference);
    link(&reference, &source);
    let mut tasks = tokio::task::JoinSet::new();
    let mut addresses = Vec::new();
    let mut listeners = Vec::new();
    for (name, target) in [
        ("source", &source),
        ("reference", &reference),
        ("external", &external),
    ] {
        target
            .set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        configure(target, &dir.path().join(name), address.port());
        addresses.push(address);
        listeners.push(listener);
    }
    for left in [&source, &reference, &external] {
        for (right, address) in [&source, &reference, &external].into_iter().zip(&addresses) {
            if left.user_id() != right.user_id() {
                advertise_configured_peer(left, right, *address);
            }
        }
        // Finish the signed roster write before the first Control exchange.
        // A concurrent first delivery turn can otherwise change its proof revision.
        left.cached_peer_snapshot_async().await.unwrap();
    }
    // Give all three hosts their own reactors before any scheduler starts.
    // The test runtime owns only the cold hold and the operation assertions.
    let [source_listener, reference_listener, external_listener]: [_; 3] =
        listeners.try_into().unwrap();
    use crate::node::test_support::IndependentPeerRuntime;
    let mut source_host =
        IndependentPeerRuntime::start_multithreaded(source.clone(), source_listener).await;
    // Only the deliberately held cold read isolates bootstrap Wake traffic.
    // Keep the real host, including history and inbound workers, running.
    let (mut reference_host, wake_start) = if held_cold_control {
        let (start, gate) = tokio::sync::oneshot::channel();
        let host = IndependentPeerRuntime::start_multithreaded_with(
            reference.clone(),
            reference_listener,
            move |node, listener| node.run_accept_loop_with_wake_gate(listener, gate),
        )
        .await;
        (host, Some(start))
    } else {
        (
            IndependentPeerRuntime::start_multithreaded(reference.clone(), reference_listener)
                .await,
            None,
        )
    };
    let mut external_host =
        IndependentPeerRuntime::start_multithreaded(external.clone(), external_listener).await;
    let cold_release = Arc::new(tokio::sync::Semaphore::new(0));
    struct ReleaseColdControl(Arc<tokio::sync::Semaphore>);
    impl Drop for ReleaseColdControl {
        fn drop(&mut self) {
            self.0.close();
        }
    }
    let _release_cold_control = ReleaseColdControl(cold_release.clone());
    let cold_control_released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    if held_cold_control {
        let (arrived, held) = tokio::sync::oneshot::channel();
        let arrived = Arc::new(Mutex::new(Some(arrived)));
        let expected = reference.identity.public();
        *source.account_session_test_hook.lock().unwrap() = Some(Arc::new({
            let release = cold_release.clone();
            move |peer, frame| {
                let release = release.clone();
                let arrived = arrived.clone();
                let expected = expected.clone();
                Box::pin(async move {
                    if peer == expected
                        && matches!(frame, crate::node::account_sync_wire::AccountHistoryFrame::DocumentsRequest { ref body }
                            if crate::node::account_documents::wire::DocumentRequest::decode(body)
                                .is_some_and(|request| request.domain == AccountDocumentDomain::GroupControl))
                    {
                        if let Some(signal) = arrived.lock().unwrap().take() {
                            let _ = signal.send(());
                        }
                        // Keep replacement requests held as well. SessionReady
                        // has already acknowledged this real authenticated read.
                        let _ = release.acquire().await;
                    }
                })
            }
        }));
        let release = cold_release.clone();
        let released = cold_control_released.clone();
        tasks.spawn(async move {
            super::cold_account_setup(held)
                .await
                .expect("the message fixture must reach its authenticated cold Control hold")
                .unwrap();
            // This exceeds the existing role-page budget, not an operation
            // deadline. The cold preparation owner must receive the response.
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            released.store(true, std::sync::atomic::Ordering::Release);
            release.close();
        });
    }
    source.publish_account_group_access(&mut None);
    let startup = super::message_action_reference::ColdReferencePair::install(&reference, &source);
    source_host.launch();
    external_host.launch();
    reference_host.launch();
    super::cold_account_control_setup(
        super::observe_account_fixture_condition(|| {
            // The held variant deliberately delays the requester publisher.
            (held_cold_control || startup.ready())
                && super::has_account_group_operation_support(
                    &reference,
                    &source,
                    Some(AccountGroupOperationKind::Text),
                )
                && super::has_account_group_operation_support(&source, &reference, None)
        }),
        pull_group_control(&reference, &source, addresses[0], group),
    )
    .await;
    drop(startup);
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
    assert!(reference.channel_members(group).is_empty());
    if held_cold_control {
        assert!(
            cold_control_released.load(std::sync::atomic::Ordering::Acquire),
            "the actual cold response must remain held beyond the role-page budget before message admission"
        );
        *source.account_session_test_hook.lock().unwrap() = None;
    }
    if let Some(start) = wake_start {
        start
            .send(())
            .expect("reference host must survive cold Control");
    }
    if fail_receive {
        reference
            .received
            .lock()
            .unwrap()
            .fail_appends_for_test(true)
            .unwrap();
    }
    for sticker in [false, true] {
        let id = reference
            .new_account_group_operation_id(&account.account_id())
            .unwrap();
        let submit = || {
            if sticker {
                reference.submit_account_group_sticker_if(
                    &account.account_id(),
                    id,
                    group,
                    AccountGroupStickerInput {
                        sticker_id: "1f602".into(),
                        fallback: "😂".as_bytes().to_vec(),
                        expires_at_ms: None,
                    },
                    |commit| commit(),
                )
            } else {
                reference.submit_account_group_text_if(
                    &account.account_id(),
                    id,
                    group,
                    AccountGroupTextInput {
                        text: b"delegated member text".to_vec(),
                        reply_to: None,
                        expires_at_ms: None,
                        protection: None,
                    },
                    |commit| commit(),
                )
            }
        };
        use super::message_action_reference::OperationTrace;
        let clock = std::time::Instant::now();
        let reference_trace = OperationTrace::install(&reference, &source, clock);
        let source_trace = OperationTrace::install(&source, &reference, clock);
        let admitted =
            submit().expect("a reference-only member must admit its own account message");
        assert!(admitted.committed_events.is_empty());
        assert_eq!(admitted.executions[0].device_id, source.user_id());
        // One functional completion owner covers source arrival, any failed
        // private-copy retry and final adoption; no subphase resets its budget.
        let status = super::functional_account_convergence(async {
            if fail_receive && !sticker {
                let (key, hash) = loop {
                    if let Some((key, hash, _)) = reference
                        .account_group_operation_inputs()
                        .into_iter()
                        .find(|(_, _, frame)| {
                            frame.projection.results.iter().any(|result| {
                                result.reference.id == id
                                    && result.status.phase == AccountGroupOperationPhase::Committed
                            })
                        })
                    {
                        break (key, hash);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                };
                reference.maintain_account_group_operation_effects();
                assert_ne!(
                    reference
                        .account_group_operation_status(&account.account_id(), id)
                        .unwrap()
                        .unwrap()
                        .phase,
                    AccountGroupOperationPhase::Committed
                );
                assert!(
                    reference
                        .operation_projection(group)
                        .unwrap()
                        .requests
                        .iter()
                        .any(|request| request.reference.id == id && request.body.is_some())
                );
                assert_ne!(
                    reference.operation_seen.lock().unwrap().get(&key),
                    Some(&hash),
                    "failed private persistence must not consume the source frame or original body"
                );
                reference
                    .received
                    .lock()
                    .unwrap()
                    .fail_appends_for_test(false)
                    .unwrap();
            }
            loop {
                let status = reference
                    .account_group_operation_status(&account.account_id(), id)
                    .unwrap()
                    .unwrap();
                if status.phase == AccountGroupOperationPhase::Committed
                    && status
                        .primary_event
                        .is_some_and(|event| match external.history(group, 20) {
                            Ok(rows) => rows.iter().any(|row| row.id == event),
                            Err(crate::node::NodeError::Log(
                                crate::eventlog::LogError::StaleCursor,
                            )) => false,
                            Err(_) => panic!("external member history query failed"),
                        })
                {
                    break status;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            reference_trace.report("reference");
            source_trace.report("source");
            panic_account_send_timeout(&source, &reference, &external, &account, id)
        });
        let event_id = status
            .primary_event
            .expect("a send has one original message ID");
        let event = external
            .log
            .lock()
            .unwrap()
            .get(&event_id)
            .unwrap()
            .unwrap();
        assert_eq!(event.kind, EventKind::Message);
        assert_eq!(
            event.author.ed25519_pub(),
            &source.identity.public().ed25519_pub
        );
        assert!(event.verify_integrity() && event.verify_signature());
        assert_eq!(submit().unwrap(), status);
        let own=reference.history(group,20).unwrap().into_iter().find(|row|row.id==event_id)
            .expect("a committed explicit own send must survive in private history even when optional history is disabled");
        assert!(own.from_me);
        assert_eq!(own.who, "you");
        assert_eq!(
            reference
                .received
                .lock()
                .unwrap()
                .entry(event_id)
                .unwrap()
                .unwrap()
                .from,
            source.user_id()
        );
        assert_eq!(own.sticker.is_some(), sticker);
        assert!(
            reference.channel_members(group).is_empty(),
            "private own copies cannot install public membership"
        );
    }
    assert_eq!(
        external
            .log
            .lock()
            .unwrap()
            .events(&group)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == EventKind::Message)
            .count(),
        2
    );
    tasks.shutdown().await;
    tokio::join!(
        reference_host.stop(),
        source_host.stop(),
        external_host.stop()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reference_member_sends_over_noise_without_public_membership_or_optional_history() {
    reference_member_send_fixture(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_private_send_copy_retries_the_same_source_frame_before_terminal_adoption() {
    reference_member_send_fixture(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reference_member_send_finishes_cold_control_before_role_page_budget() {
    reference_member_send_fixture(false, true).await;
}

#[tokio::test]
async fn old_operation_source_never_receives_an_unsupported_send_body() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    let genesis = legacy_group(&source, &external);
    let group = genesis.conversation_id;
    install(&source, &genesis);
    link(&source, &reference);
    link(&reference, &source);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    configure(&source, &dir.path().join("source"), address.port());
    configure(&reference, &dir.path().join("reference"), 9);
    for node in [&reference, &source] {
        node.set_device_sync_category(SyncCategory::History, false)
            .unwrap();
    }
    source.publish_account_group_access(&mut None);
    let server = inbound_server(source.clone(), listener);
    pull_group_control(&reference, &source, address, group).await;
    reference.group_operation_versions.lock().unwrap().insert(
        source.user_id(),
        crate::node::account_documents::sync::GroupOperationSupport {
            public: source.identity.public(),
            observed_at: std::time::Instant::now(),
            kinds: AccountGroupOperationKind::legacy_capabilities(),
        },
    );
    let id = reference
        .new_account_group_operation_id(&account.account_id())
        .unwrap();
    let status = reference
        .submit_account_group_text_if(
            &account.account_id(),
            id,
            group,
            AccountGroupTextInput {
                text: b"wait for a capable executor".to_vec(),
                reply_to: None,
                expires_at_ms: None,
                protection: None,
            },
            |commit| commit(),
        )
        .unwrap();
    assert_eq!(status.phase, AccountGroupOperationPhase::WaitingForExecutor);
    assert!(
        reference
            .operation_projection(group)
            .unwrap()
            .requests
            .is_empty(),
        "an old v1 source must not receive a body which it can only reject as unsupported"
    );
    // Let the real local owner finish publishing under the old capability
    // before accepting the authenticated upgrade. No status polls or periodic
    // ticks may rescue a request left out of the signed document.
    let held = Arc::new(AtomicBool::new(false));
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    *reference.account_document_read_test_hook.lock().unwrap() = Some(Arc::new({
        let held = held.clone();
        let release = release.clone();
        let exact = source.identity.public();
        move |peer, request| {
            let gate = (peer == exact && request.domain == AccountDocumentDomain::GroupControl)
                .then(|| (held.clone(), release.clone()));
            Box::pin(async move {
                if let Some((held, release)) = gate {
                    held.store(true, Ordering::Release);
                    let _ = release.acquire().await;
                }
            })
        }
    }));
    let idle = Arc::new(AtomicBool::new(false));
    *reference.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let idle = idle.clone();
        move |_, phase| {
            if let Some(state) = phase.strip_prefix("account_owner_local_state idle=") {
                idle.store(state == "true", Ordering::Release);
            }
        }
    }));
    let key = crate::node::AccountDocumentKey::GroupOperation {
        channel: hex::encode(group.as_bytes()),
        source_device: reference.user_id(),
    };
    let published = || {
        let document = reference.account_document(&key).unwrap().unwrap();
        crate::node::account_group::operations::wire::OperationFrame::decode(
            document.payload(),
            &account.public().ed25519_pub,
        )
        .unwrap()
    };
    let mut workers = tokio::task::JoinSet::new();
    workers.spawn(reference.clone().run_account_history_loop_with_tick(None));
    let prepared = super::cold_account_setup(super::observe_account_fixture_condition(|| {
        held.load(Ordering::Acquire)
            && idle.load(Ordering::Acquire)
            && reference.account_document_meta(&key).is_some()
    }))
    .await;
    let initial = prepared.is_ok().then(published);
    let mut updates = reference.subscribe_account_documents();
    release.close();
    let recovered = super::functional_account_convergence(async {
        while let Some(first) = initial.as_ref() {
            if reference
                .account_document_meta(&key)
                .is_some_and(|meta| meta.revision > first.revision)
            {
                break;
            }
            updates.changed().await.unwrap();
        }
    })
    .await;
    workers.shutdown().await;
    server.abort();
    let _ = server.await;
    prepared.expect("the unsupported publication and authenticated Control read must be ready");
    assert!(initial.unwrap().projection.requests.is_empty());
    assert!(reference.account_group_operation_ready_for(
        &source.identity.public(),
        AccountGroupOperationKind::Text
    ));
    recovered.expect(
        "newly authenticated Text support must republish the waiting request without polling",
    );
    let requests = published().projection.requests;
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].reference.id, id);
    assert!(requests[0].body.is_some());
}

#[tokio::test]
async fn source_rejects_a_valid_signed_send_beyond_the_ordinary_expiry_horizon() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let genesis = legacy_group(&owner, &source);
    let group = genesis.conversation_id;
    install(&source, &genesis);
    let executor = source
        .account_group_access(group)
        .unwrap()
        .sources
        .into_iter()
        .find(|candidate| candidate.device == source.identity.public())
        .unwrap();
    assert_eq!(executor.role, AccountGroupRole::Member);
    let id = source
        .new_account_group_operation_id(&account.account_id())
        .unwrap();
    let body = crate::node::MessageBody::new(b"remote future deadline".to_vec(), None).encode();
    let deadline = crate::node::node::now_millis() + 60 * 24 * 60 * 60 * 1000;
    let operation = AccountGroupOperation::Send {
        message: PreparedAccountGroupMessage::from_plaintext(
            AccountGroupOperationKind::Text,
            crate::expiry::wrap(&body, Some(deadline)),
        )
        .unwrap(),
    };
    let reference = crate::node::account_group::operations::journal::OperationReference::new(
        &source, id, group, &operation, executor,
    );
    assert!(reference.valid(&account.public().ed25519_pub));
    source.seed_account_group_request_for_test(reference, operation);
    source.maintain_account_group_operation_effects();
    assert_eq!(
        source
            .account_group_operation_status(&account.account_id(), id)
            .unwrap()
            .unwrap()
            .phase,
        AccountGroupOperationPhase::Rejected {
            reason: AccountGroupOperationRejection::InvalidPayload
        }
    );
    assert_eq!(
        source
            .log
            .lock()
            .unwrap()
            .events(&group)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == EventKind::Message)
            .count(),
        0
    );
}

#[cfg(unix)]
#[test]
fn an_existing_live_send_copy_requires_writable_storage_before_terminal_adoption() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let requester = node(&dir.path().join("requester"), &account);
    let group = new_channel_id();
    let event_id = EventId::new([0x69; 32]);
    let plaintext = crate::node::MessageBody::new(b"already received live".to_vec(), None).encode();
    requester
        .received
        .lock()
        .unwrap()
        .record(group, requester.user_id(), 1, &plaintext, event_id)
        .unwrap();
    let row = crate::node::received_log::ReceivedEntry {
        event_id,
        conversation: group,
        from: requester.user_id(),
        wall_clock: 2,
        plaintext,
    };
    requester
        .received
        .lock()
        .unwrap()
        .fail_appends_for_test(true)
        .unwrap();
    let result = requester.import_own_account_channel_copy(&row);
    requester
        .received
        .lock()
        .unwrap()
        .fail_appends_for_test(false)
        .unwrap();
    assert!(
        result.is_err(),
        "an existing live row cannot bypass a failed durable publication barrier"
    );
    requester.import_own_account_channel_copy(&row).unwrap();
    assert_eq!(
        requester
            .received
            .lock()
            .unwrap()
            .entry(event_id)
            .unwrap()
            .unwrap()
            .wall_clock,
        1,
        "sync must preserve the original local receive timestamp"
    );
}

#[tokio::test]
async fn prepared_member_send_recovers_exact_sidecars_and_terminal_on_node_restart() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let path = dir.path().join("source");
    let source = node(&path, &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let genesis = legacy_group(&owner, &source);
    let group = genesis.conversation_id;
    install(&source, &genesis);
    let id = source
        .new_account_group_operation_id(&account.account_id())
        .unwrap();
    let input = AccountGroupTextInput {
        text: b"original restart body".to_vec(),
        reply_to: None,
        expires_at_ms: None,
        protection: Some(MessageProtection::Click),
    };
    source
        .submit_account_group_text_if(&account.account_id(), id, group, input.clone(), |commit| {
            commit()
        })
        .unwrap();
    assert!(
        source
            .interrupt_account_group_completion_for_test(group, id)
            .is_err()
    );
    assert_eq!(
        source.delivery.lock().unwrap().pending_transactions().len(),
        1
    );
    let effect = source
        .log
        .lock()
        .unwrap()
        .events(&group)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == EventKind::Message)
        .unwrap();
    assert_eq!(source.sentlog.lock().unwrap().entries(&group).len(), 1);
    let secrets = source.identity.secret_bytes();
    drop(source);
    let (dm, _) = mpsc::unbounded_channel();
    let (channels, _) = mpsc::unbounded_channel();
    let (files, _) = mpsc::unbounded_channel();
    let restarted = Node::open_with_account(
        DeviceIdentity::from_secret_bytes(secrets.0, secrets.1),
        Account::from_secret_bytes(account.secret_bytes()),
        Arc::new(Mutex::new(Roster::default())),
        dm,
        channels,
        files,
        &path.join("events.log"),
        &path.join("sent.log"),
        "pw",
    )
    .unwrap();
    let status = restarted
        .account_group_operation_status(&account.account_id(), id)
        .unwrap()
        .unwrap();
    assert_eq!(status.phase, AccountGroupOperationPhase::Committed);
    assert_eq!(status.primary_event, Some(effect.id));
    assert!(
        restarted
            .delivery
            .lock()
            .unwrap()
            .pending_transactions()
            .is_empty()
    );
    assert_eq!(restarted.sentlog.lock().unwrap().entries(&group).len(), 1);
    assert_eq!(
        restarted
            .submit_account_group_text_if(&account.account_id(), id, group, input, |commit| commit(
            ))
            .unwrap(),
        status
    );
    restarted.maintain_account_group_operation_effects();
    assert_eq!(
        restarted
            .log
            .lock()
            .unwrap()
            .events(&group)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == EventKind::Message)
            .count(),
        1
    );
}

#[tokio::test]
async fn private_send_completion_rejects_forged_or_unrelated_public_event_proofs() {
    use crate::node::account_group::operations::wire::OperationFrame;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let genesis = legacy_group(&owner, &source);
    let group = genesis.conversation_id;
    install(&source, &genesis);
    let id = source
        .new_account_group_operation_id(&account.account_id())
        .unwrap();
    source
        .submit_account_group_text_if(
            &account.account_id(),
            id,
            group,
            AccountGroupTextInput {
                text: b"bound to original event".to_vec(),
                reply_to: None,
                expires_at_ms: None,
                protection: None,
            },
            |commit| commit(),
        )
        .unwrap();
    source.maintain_account_group_operation_effects();
    let original = source.operation_projection(group).unwrap();
    assert!(original.results[0].message_event.is_some());
    assert!(
        OperationFrame::decode(
            &OperationFrame::new(&source, group, 1, original.clone()).encode(),
            &account.public().ed25519_pub
        )
        .is_some()
    );
    for case in 0..3 {
        let mut changed = original.clone();
        let event = changed.results[0].message_event.as_mut().unwrap();
        match case {
            0 => *event = genesis.clone(),
            1 => event.wall_clock += 1,
            _ => {
                *event = Event::new(
                    &owner.identity,
                    group,
                    3,
                    vec![genesis.id],
                    3,
                    3,
                    EventKind::Message,
                    b"another valid signer".to_vec(),
                );
                let foreign_id = event.id;
                changed.results[0].status.primary_event = Some(foreign_id);
                changed.results[0].status.committed_events = vec![foreign_id];
            }
        }
        let frame = OperationFrame::new(&source, group, 2, changed);
        assert!(
            OperationFrame::decode(&frame.encode(), &account.public().ed25519_pub).is_none(),
            "a newly signed private head cannot forge its public source event proof"
        );
    }
}

#[tokio::test]
async fn account_operation_fanout_retries_original_effect_after_local_admission_backpressure() {
    account_operation_send_confirms_exact_custody(true, true).await;
}
