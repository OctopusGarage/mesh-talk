use super::*;

// Exercise the real participant tasks, without sharing a database or relying
// on multicast between test processes.
pub(super) fn observe(observer: &MobileSession, peer: &MobileSession) {
    let announce = peer
        .access(|s, _| {
            Ok(s.node
                .signed_announce(&s.name, s.lan.as_ref().unwrap().listen_tcp_port()))
        })
        .unwrap();
    observer
        .access(|s, _| {
            s.roster.lock().unwrap().update(
                &announce,
                Ipv4Addr::LOCALHOST.into(),
                &s.node.user_id(),
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn protected_rows_require_fresh_proof_for_the_exact_message_and_never_fill_a_preview() {
    use crate::chat::Protection;
    use mesh_talk_core::node::MessageProtection;
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let sender = create(&a, "Sender");
    let reader = MobileSession::register(
        b.path().to_str().unwrap().into(),
        "viewer".into(),
        PASSWORD.into(),
        "Reader".into(),
    )
    .unwrap();
    let own = sender.identity().unwrap().account_id;
    let peer = reader.identity().unwrap().account_id;
    visible(&sender);
    visible(&reader);
    observe(&sender, &reader);
    observe(&reader, &sender);
    let send = |mode| {
        sender
            .access(|s, runtime| {
                let id = runtime
                    .block_on(s.node.enqueue_protected_to_account_expiring_if(
                        &peer,
                        b"visible once",
                        None,
                        Some(s.node.expiry_now() + 300_000),
                        mode,
                        |commit| commit(),
                    ))
                    .unwrap();
                Ok(hex::encode(id.as_bytes()))
            })
            .unwrap()
    };
    let tap = send(MessageProtection::Click);
    let locked = send(MessageProtection::Authenticate);
    wait_for(|| reader.history(own.clone(), 4).unwrap().len() == 2);
    for (phone, source) in [(&reader, &own), (&sender, &peer)] {
        let rows = phone.history(source.clone(), 4).unwrap();
        let row = rows.iter().find(|m| m.id == locked).unwrap();
        assert!(row.unavailable && row.text.is_empty() && row.attachment.is_none());
        assert_eq!(row.protection, Some(Protection::Authenticate));
        let read = |id: &str, password: Option<&str>| {
            phone.reveal_message(source.clone(), id.into(), password.map(str::to_owned))
        };
        assert_eq!(read(&tap, None).unwrap().body, b"visible once");
        assert!(read(&locked, None).is_err());
        assert!(read(&locked, Some("invalid")).is_err());
        let opened = read(&locked, Some(PASSWORD)).unwrap();
        assert!(!opened.image);
        assert_eq!(opened.body, b"visible once");
        assert!(
            opened
                .expires_in_ms
                .is_some_and(|ms| ms > 0 && ms <= 300_000)
        );
        assert!(read(&locked, None).is_err());
        assert!(read(&"ab".repeat(32), Some(PASSWORD)).is_err());
        assert!(
            phone
                .reveal_message(
                    phone.identity().unwrap().account_id,
                    locked.clone(),
                    Some(PASSWORD.into())
                )
                .is_err()
        );
        assert!(phone.favorite_text(source.clone(), tap.clone()).is_err());
        assert!(
            phone
                .copy_messages(source.clone(), None, vec![locked.clone()])
                .is_err()
        );
        assert!(
            phone
                .history(source.clone(), 4)
                .unwrap()
                .iter()
                .all(|m| m.text.is_empty())
        );
    }
    let bytes = b"\x89PNG\r\n\x1a\nprivate image bytes";
    let path = a.path().join("not-a-preview.png");
    std::fs::write(&path, bytes).unwrap();
    let image = sender
        .access(|s, rt| {
            let (id, _) = rt
                .block_on(
                    s.node
                        .enqueue_protected_file_to_account_progress_expiring_if(
                            &peer,
                            &path,
                            mesh_talk_core::file::FileKind::Media,
                            |_| {},
                            None,
                            MessageProtection::Click,
                            |commit| commit(),
                        ),
                )
                .unwrap();
            Ok(hex::encode(id.as_bytes()))
        })
        .unwrap();
    wait_for(|| {
        reader
            .reveal_message(own.clone(), image.clone(), None)
            .is_ok_and(|shown| shown.image && shown.body == bytes)
    });
    let row = reader
        .history(own.clone(), 4)
        .unwrap()
        .into_iter()
        .find(|m| m.id == image)
        .unwrap();
    assert!(row.unavailable && row.text.is_empty() && row.attachment.is_none());
    assert_eq!(row.protection, Some(Protection::Click));
    assert!(reader.attachment_preview(own.clone(), image).is_err());
    assert!(
        reader
            .find_messages(own.clone(), "visible once".into())
            .unwrap()
            .ids
            .is_empty()
    );
    reader.lock().unwrap();
    assert!(reader.reveal_message(own, tap, None).is_err());
    sender.lock().unwrap();
}

#[test]
fn text_expiry_is_local_recoverable_and_part_of_the_request() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let sender = create(&a, "Sender");
    let reader = create(&b, "Reader");
    let own = sender.identity().unwrap().account_id;
    let peer = reader.identity().unwrap().account_id;
    visible(&sender);
    visible(&reader);
    observe(&sender, &reader);
    observe(&reader, &sender);
    assert!(sender.set_text_expiry(own.clone(), Some(60_000)).is_err());
    assert!(sender.set_text_expiry(peer.clone(), Some(1_234)).is_err());
    assert_eq!(sender.text_expiry(peer.clone()).unwrap(), None);
    let initial = sender
        .send(peer.clone(), "hello".into(), None, "a1".repeat(32))
        .unwrap();
    wait_for(|| {
        reader
            .history(own.clone(), 4)
            .unwrap()
            .iter()
            .any(|row| row.id == initial)
    });
    sender.set_text_expiry(peer.clone(), Some(300_000)).unwrap();
    assert_eq!(reader.text_expiry(own.clone()).unwrap(), None);
    let deadline = sender
        .access(|s, _| Ok(s.node.expiry_now() + 300_000))
        .unwrap();
    let request = "a2".repeat(32);
    let text = "from before restart".to_string();
    assert!(
        sender
            .stage_send(peer.clone(), text.clone(), None, request.clone())
            .is_err()
    );
    assert!(
        sender
            .stage_text(peer.clone(), text.clone(), None, request.clone(), Some(1))
            .is_err()
    );
    sender
        .stage_text(
            peer.clone(),
            text.clone(),
            None,
            request.clone(),
            Some(deadline),
        )
        .unwrap();
    sender
        .save_draft(peer.clone(), "next".into(), None)
        .unwrap();
    sender.lock().unwrap();
    let sender =
        MobileSession::open(a.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap();
    assert_eq!(sender.text_expiry(peer.clone()).unwrap(), Some(300_000));
    let pending = sender.pending_send(peer.clone()).unwrap().unwrap();
    assert_eq!(pending.expires_at_ms, Some(deadline));
    sender.set_text_expiry(peer.clone(), None).unwrap();
    let retry =
        |expiry| sender.send_text(peer.clone(), text.clone(), None, request.clone(), expiry);
    assert_eq!(retry(None), Err(MobileError::Conflict));
    assert_eq!(retry(Some(deadline + 1)), Err(MobileError::Conflict));
    let id = retry(Some(deadline)).unwrap();
    assert_eq!(retry(Some(deadline)).unwrap(), id);
    assert_eq!(sender.draft(peer.clone()).unwrap().text, "next");
    let rows = sender.history(peer.clone(), 5).unwrap();
    let timed = rows.iter().find(|m| m.id == id).unwrap();
    assert!(timed.expires_in_ms.is_some_and(|v| v > 0 && v <= 300_000));
    assert!(
        sender
            .copy_messages(peer.clone(), None, vec![id.clone()])
            .is_err()
    );
    visible(&sender);
    observe(&sender, &reader);
    observe(&reader, &sender);
    wait_for(|| {
        reader
            .history(own.clone(), 4)
            .unwrap()
            .iter()
            .any(|row| row.id == id && row.expires_in_ms.is_some())
    });
    reader.lock().unwrap();
    sender.lock().unwrap();
}

#[test]
fn sticker_media_crosses_a_live_private_route_without_an_installed_pack() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let sender = create(&a, "Sender");
    let reader = create(&b, "Reader");
    let first = sender.identity().unwrap().account_id;
    let second = reader.identity().unwrap().account_id;
    visible(&sender);
    visible(&reader);
    observe(&sender, &reader);
    observe(&reader, &sender);
    let bytes = crate::tests::attachments::sticker_png();
    let upload = sender
        .begin_file(second, crate::tests::attachments::SUN_STICKER.into(), true)
        .unwrap();
    upload.write_chunk(bytes.clone()).unwrap();
    sender.submit_file(upload).unwrap();
    let newest = || reader.history(first.clone(), 1).unwrap().pop();
    wait_for(|| newest().is_some());
    let row = newest().unwrap();
    let card = row.attachment.unwrap();
    assert_eq!(card.name, "早安.png");
    assert_eq!(card.sticker.unwrap().label.as_deref(), Some("早安"));
    assert_eq!(
        reader
            .find_messages(first.clone(), "早安".into())
            .unwrap()
            .ids,
        std::slice::from_ref(&row.id)
    );
    let status = || {
        reader
            .attachment_status(first.clone(), row.id.clone())
            .unwrap()
    };
    if matches!(status().consent, crate::chat::attachments::FileConsent::Ask) {
        assert!(
            reader
                .attachment_preview(first.clone(), row.id.clone())
                .is_err()
        );
        reader
            .decide_file(first.clone(), row.id.clone(), true)
            .unwrap();
    }
    wait_for(|| status().ready);
    assert_eq!(reader.attachment_preview(first, row.id).unwrap(), bytes);
    sender.lock().unwrap();
    reader.lock().unwrap();
}

#[test]
fn file_offer_can_be_declined_then_accepted_over_a_live_private_route() {
    use crate::chat::attachments::FileConsent;
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let sender = create(&a, "Sender");
    let reader = create(&b, "Reader");
    let first = sender.identity().unwrap().account_id;
    let second = reader.identity().unwrap().account_id;
    reader
        .access(|s, _| {
            s.node.set_attachment_global_auto(false).unwrap();
            Ok(())
        })
        .unwrap();
    visible(&sender);
    visible(&reader);
    observe(&sender, &reader);
    observe(&reader, &sender);
    let upload = sender
        .begin_file(second.clone(), "report.bin".into(), false)
        .unwrap();
    let block = vec![7; 256 * 1024];
    upload.write_chunk(block.clone()).unwrap();
    upload.write_chunk(vec![8; 19]).unwrap();
    sender.submit_file(upload).unwrap();
    let cards = || reader.history(first.clone(), 5).unwrap();
    wait_for(|| cards().iter().any(|m| m.attachment.is_some()));
    let card = cards()
        .into_iter()
        .find(|m| m.attachment.is_some())
        .unwrap();
    let status = || {
        reader
            .attachment_status(first.clone(), card.id.clone())
            .unwrap()
    };
    assert!(matches!(status().consent, FileConsent::Ask));
    assert!(!status().ready);
    let incoming = || {
        reader
            .transfer_page(first.clone(), None)
            .unwrap()
            .items
            .pop()
            .unwrap()
    };
    let request = incoming();
    assert_eq!(request.id, card.id);
    assert!(!request.mine && request.delivery.is_none());
    assert!(matches!(request.status.unwrap().consent, FileConsent::Ask));
    let outbound = sender
        .transfer_page(second.clone(), None)
        .unwrap()
        .items
        .pop()
        .unwrap();
    assert!(outbound.mine && outbound.status.unwrap().ready);
    assert!(!outbound.delivery.unwrap().delivered);
    reader
        .decide_file(first.clone(), card.id.clone(), false)
        .unwrap();
    assert!(matches!(status().consent, FileConsent::Declined));
    assert!(matches!(
        incoming().status.unwrap().consent,
        FileConsent::Declined
    ));
    assert!(reader.export_file(first.clone(), card.id.clone()).is_err());
    assert!(
        reader
            .favorite_attachment(first.clone(), card.id.clone())
            .is_err()
    );
    assert!(
        reader
            .forward_attachment(ForwardSelection {
                operation_id: reader.forward_operation_id("7d".repeat(32)).unwrap(),
                source: first.clone(),
                anchor: None,
                message_ids: vec![card.id.clone()],
                destination: reader.identity().unwrap().account_id,
                merged: false,
            })
            .is_err()
    );
    reader
        .decide_file(first.clone(), card.id.clone(), true)
        .unwrap();
    wait_for(|| status().ready);
    assert!(incoming().status.unwrap().ready);
    assert_eq!(
        reader
            .transfer_card(first.clone(), card.id.clone())
            .unwrap()
            .name,
        "report.bin"
    );
    reader
        .favorite_attachment(first.clone(), card.id.clone())
        .unwrap();
    let saved = reader
        .favorites("report.bin".into(), 0)
        .unwrap()
        .items
        .pop()
        .unwrap();
    let selection = crate::FavoriteAttachmentRef {
        query: "report.bin".into(),
        offset: 0,
        version: saved.version,
        message_id: card.id.clone(),
    };
    let copy = reader.export_favorite_file(selection).unwrap();
    assert_eq!(copy.read_chunk().unwrap(), block);
    assert_eq!(copy.read_chunk().unwrap(), vec![8; 19]);
    drop(copy);
    let download = reader.export_file(first.clone(), card.id).unwrap();
    assert_eq!(download.read_chunk().unwrap(), block);
    assert_eq!(download.read_chunk().unwrap(), vec![8; 19]);
    assert!(download.read_chunk().unwrap().is_empty());
    reader.lock().unwrap();
    sender.lock().unwrap();
}

#[test]
fn paused_receipt_survives_reopen_and_resumes_the_same_private_file() {
    use crate::chat::attachments::FileConsent;
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let sender = create(&a, "Sender");
    let reader = create(&b, "Reader");
    let from = sender.identity().unwrap().account_id;
    let to = reader.identity().unwrap().account_id;
    reader
        .access(|s, _| {
            s.node.set_attachment_global_auto(false).unwrap();
            Ok(())
        })
        .unwrap();
    visible(&sender);
    visible(&reader);
    observe(&sender, &reader);
    observe(&reader, &sender);
    let upload = sender.begin_file(to, "long.bin".into(), false).unwrap();
    let block = vec![67; 256 * 1024];
    for _ in 0..3 {
        upload.write_chunk(block.clone()).unwrap();
    }
    sender.submit_file(upload).unwrap();
    wait_for(|| {
        reader
            .history(from.clone(), 3)
            .unwrap()
            .iter()
            .any(|m| m.attachment.is_some())
    });
    let id = reader.history(from.clone(), 3).unwrap().pop().unwrap().id;
    // Commit the signed peer snapshot just as the phone's inbox would.
    reader.inbox().unwrap();
    reader.disconnect().unwrap();
    assert!(!reader.identity().unwrap().connected);
    assert!(matches!(
        reader
            .attachment_status(from.clone(), id.clone())
            .unwrap()
            .consent,
        FileConsent::Ask
    ));
    assert!(reader.pause_file(from.clone(), id.clone()).is_err());
    reader.decide_file(from.clone(), id.clone(), true).unwrap();
    reader.pause_file(from.clone(), id.clone()).unwrap();
    assert!(matches!(
        reader
            .attachment_status(from.clone(), id.clone())
            .unwrap()
            .consent,
        FileConsent::Paused
    ));
    reader.lock().unwrap();
    drop(reader);
    let reader =
        MobileSession::open(b.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap();
    let state = || reader.attachment_status(from.clone(), id.clone()).unwrap();
    reader
        .access(|s, _| {
            s.node.set_attachment_global_auto(true).unwrap();
            Ok(())
        })
        .unwrap();
    assert!(matches!(state().consent, FileConsent::Paused));
    assert!(!reader.identity().unwrap().connected);
    assert!(!state().ready);
    assert!(reader.export_file(from.clone(), id.clone()).is_err());
    visible(&reader);
    observe(&reader, &sender);
    observe(&sender, &reader);
    reader.decide_file(from.clone(), id.clone(), true).unwrap();
    wait_for(|| state().ready);
    assert!(matches!(state().consent, FileConsent::Accepted));
    assert!(reader.pause_file(from.clone(), id.clone()).is_err());
    let result = reader.export_file(from.clone(), id).unwrap();
    for _ in 0..3 {
        assert_eq!(result.read_chunk().unwrap(), block);
    }
    assert!(result.read_chunk().unwrap().is_empty());
    assert_eq!(reader.history(from, 3).unwrap().len(), 1);
    reader.lock().unwrap();
    sender.lock().unwrap();
}

#[test]
fn linked_devices_reconcile_offline_edits_without_history_or_a_second_save() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = create(&first, "Alice");
    let source = visible(&owner);
    let code = owner
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&second, &source), &source, &code, false).unwrap();
    let phone = sign_in(&second, "alice", PASSWORD).unwrap();
    let stale = owner.my_profile().unwrap();
    let mut edit = phone.my_profile().unwrap();
    edit.display_name = "Name from phone".into();
    edit.bio = "Saved while disconnected".into();
    let saved = phone.save_my_profile(edit).unwrap();
    owner
        .set_appearance(
            saved.account_id.clone(),
            AppearanceField::Language,
            Some("ja".into()),
        )
        .unwrap();
    assert!(!phone.device_overview().unwrap().history_enabled);
    assert_eq!(phone.appearance().unwrap().language, None);
    visible(&phone);
    observe(&owner, &phone);
    observe(&phone, &owner);

    wait_for(|| owner.my_profile().unwrap() == saved);
    wait_for(|| phone.appearance().unwrap().language.as_deref() == Some("ja"));
    owner.inbox().unwrap();
    assert_eq!(owner.identity().unwrap().display_name, saved.display_name);
    assert_eq!(owner.save_my_profile(stale), Err(MobileError::Conflict));
    owner.lock().unwrap();
    phone.lock().unwrap();

    let reopened = sign_in(&second, "alice", PASSWORD).unwrap();
    assert_eq!(reopened.my_profile().unwrap(), saved);
    assert_eq!(
        reopened.appearance().unwrap().language.as_deref(),
        Some("ja")
    );
    assert!(!reopened.device_overview().unwrap().history_enabled);
    reopened.lock().unwrap();
}

#[test]
fn online_edits_reach_a_different_account_without_a_new_announcement() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let alice = create(&a, "Alice");
    let bob = create(&b, "Bob");
    visible(&alice);
    visible(&bob);
    observe(&alice, &bob);
    observe(&bob, &alice);
    let mut edit = alice.my_profile().unwrap();
    let account = edit.account_id.clone();
    let received = || {
        bob.access(|s, _| Ok(s.node.account_profile(&account).unwrap()))
            .unwrap()
    };
    wait_for(|| received().is_some());
    edit.display_name = "Alicia".into();
    edit.bio = "A new bio".into();
    alice.save_my_profile(edit).unwrap();
    wait_for(|| received().is_some_and(|p| p.display_name == "Alicia" && p.bio == "A new bio"));
    alice.lock().unwrap();
    bob.lock().unwrap();
}

#[test]
fn authenticator_changes_use_private_access_and_leave_both_history_choices_alone() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = create(&first, "Alice");
    let source = visible(&owner);
    let code = owner
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&second, &source), &source, &code, false).unwrap();
    let phone = sign_in(&second, "alice", PASSWORD).unwrap();
    let account = owner.identity().unwrap().account_id;
    let editor = owner.security_editor(account.clone()).unwrap();
    let setup = owner
        .begin_authenticator(editor.clone(), PASSWORD.into())
        .unwrap();
    let proof = editor.test_code();
    let status = owner.confirm_authenticator(editor, proof).unwrap();
    assert!(status.enabled && !status.sync_pending);
    assert!(owner.device_overview().unwrap().history_enabled);
    assert!(!phone.security_status().unwrap().enabled);
    visible(&phone);
    observe(&owner, &phone);
    observe(&phone, &owner);
    wait_for(|| phone.security_status().unwrap().enabled);
    assert!(!phone.device_overview().unwrap().history_enabled);
    phone.lock().unwrap();
    assert!(matches!(
        sign_in(&second, "alice", PASSWORD),
        Err(MobileError::SecondFactor)
    ));
    let phone = MobileSession::sign_in(
        root(&second),
        "alice".into(),
        PASSWORD.into(),
        Some(setup.recovery_codes[0].clone()),
    )
    .unwrap();
    assert_eq!(phone.security_status().unwrap().recovery_remaining, 9);
    assert_eq!(owner.security_status().unwrap().recovery_remaining, 10);
    let flow = phone.security_editor(account).unwrap();
    let status = phone
        .disable_authenticator(flow, PASSWORD.into(), setup.recovery_codes[1].clone())
        .unwrap();
    assert!(!status.enabled && !status.sync_pending);
    visible(&phone);
    observe(&owner, &phone);
    observe(&phone, &owner);
    wait_for(|| !owner.security_status().unwrap().enabled);
    assert!(owner.device_overview().unwrap().history_enabled);
    assert!(!phone.device_overview().unwrap().history_enabled);
    owner.lock().unwrap();
    phone.lock().unwrap();
    for dir in [&first, &second] {
        let opened = sign_in(dir, "alice", PASSWORD).unwrap();
        assert!(!opened.security_status().unwrap().enabled);
        opened.lock().unwrap();
    }
}

#[test]
fn committed_local_policy_survives_a_missing_publication_and_retries_only_after_reauthentication() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Travel");
    visible(&phone);
    phone
        .start_linking("alice".into(), PASSWORD.into())
        .unwrap();
    phone.stop_linking().unwrap();
    phone.disconnect().unwrap();
    let id = phone.identity().unwrap().account_id;
    let flow = phone.security_editor(id.clone()).unwrap();
    let setup = phone
        .begin_authenticator(flow.clone(), PASSWORD.into())
        .unwrap();
    flow.commit_local_for_test(&phone);
    assert!(phone.security_status().unwrap().sync_pending);
    phone.lock().unwrap();
    assert!(matches!(
        sign_in(&dir, "alice", PASSWORD),
        Err(MobileError::SecondFactor)
    ));
    let phone = MobileSession::sign_in(
        root(&dir),
        "alice".into(),
        PASSWORD.into(),
        Some(setup.recovery_codes[0].clone()),
    )
    .unwrap();
    let flow = phone.security_editor(id.clone()).unwrap();
    assert!(
        phone
            .retry_security_sync(flow.clone(), "wrong".into())
            .is_err()
    );
    assert!(phone.security_status().unwrap().sync_pending);
    let current = phone.retry_security_sync(flow, PASSWORD.into()).unwrap();
    assert!(current.enabled && !current.sync_pending);
    assert_eq!(current.recovery_remaining, 9);
    phone.lock().unwrap();
    let opened = MobileSession::sign_in(
        root(&dir),
        "alice".into(),
        PASSWORD.into(),
        Some(setup.recovery_codes[1].clone()),
    )
    .unwrap();
    assert!(!opened.security_status().unwrap().sync_pending);
}

#[test]
fn alerts_start_at_consent_and_do_not_replay_unread_or_local_messages() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let phone = create(&a, "Alice");
    let peer = create(&b, "Bob");
    assert!(phone.set_message_alerts(true).is_err());
    visible(&phone);
    visible(&peer);
    observe(&phone, &peer);
    observe(&peer, &phone);
    let own = phone.identity().unwrap().account_id;
    let chat = peer.identity().unwrap().account_id;
    let send = |n: u8| {
        let id = peer
            .send(
                own.clone(),
                format!("message {n}"),
                None,
                hex::encode([n; 32]),
            )
            .unwrap();
        wait_for(|| {
            phone
                .history(chat.clone(), 8)
                .unwrap()
                .iter()
                .any(|m| m.id == id)
        });
        id
    };
    let page = || phone.inbox_page(false, None, Some(chat.clone())).unwrap();
    send(1);
    // The first inbox turn after consent has pre-consent work still queued.
    phone.set_message_alerts(true).unwrap();
    let second = send(2);
    let backlog = page();
    assert!(backlog.more);
    assert!(backlog.new_alerts.is_empty());
    assert_eq!(backlog.selected.unwrap().unread, 1);
    let live = phone.notification_inbox().unwrap();
    assert!(phone.notification_target(own.clone()).is_err());
    assert_eq!(
        phone
            .notification_target(chat.clone())
            .unwrap()
            .unwrap()
            .account_id,
        chat
    );
    assert!(
        live.people.is_empty() && live.selected.is_none(),
        "a covered screen must not read contact or draft previews"
    );
    assert_eq!(live.new_alerts, std::slice::from_ref(&chat));
    let later = page();
    assert_eq!(later.selected.unwrap().unread, 2);
    assert!(later.new_alerts.is_empty());
    assert_eq!(later.active_alerts, std::slice::from_ref(&chat));
    phone.mark_visible(chat.clone(), vec![second]).unwrap();
    assert!(phone.notification_target(chat.clone()).is_err());
    let read = page();
    assert!(read.active_alerts.is_empty());
    assert_eq!(read.selected.unwrap().unread, 1);
    phone
        .send(own.clone(), "local".into(), None, "ef".repeat(32))
        .unwrap();
    assert!(page().new_alerts.is_empty());
    phone.set_message_alerts(false).unwrap();
    send(3);
    assert!(page().new_alerts.is_empty());
    phone.set_message_alerts(true).unwrap();
    send(4);
    assert_eq!(page().new_alerts, std::slice::from_ref(&chat));
    phone.disconnect().unwrap();
    assert!(phone.notification_inbox().is_err());
    assert!(phone.notification_target(chat.clone()).is_err());
    assert!(page().active_alerts.is_empty());
    phone.lock().unwrap();
    let recovered = MobileSession::open(root(&a), PASSWORD.into(), None).unwrap();
    let inbox = recovered.inbox_page(false, None, Some(chat)).unwrap();
    assert_eq!(inbox.selected.unwrap().unread, 3);
    assert!(inbox.new_alerts.is_empty());
    assert!(inbox.active_alerts.is_empty());
}

#[test]
fn saved_unread_cut_recovers_before_ack_and_honors_a_linked_read() {
    use mesh_talk_core::node::{DocumentConversation, ReceptionConsumer, ReceptionLimit};
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let c = tempfile::tempdir().unwrap();
    let owner = create(&a, "Alice");
    let peer = create(&b, "Bob");
    let own = owner.identity().unwrap().account_id;
    let account = peer.identity().unwrap().account_id;
    let source = visible(&owner);
    visible(&peer);
    observe(&owner, &peer);
    observe(&peer, &owner);
    let id = peer
        .send(own, "Incoming".into(), None, "e5".repeat(32))
        .unwrap();
    wait_for(|| owner.history(account.clone(), 2).unwrap().len() == 1);
    peer.lock().unwrap();
    let code = owner
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&c, &source), &source, &code, true).unwrap();
    let phone = sign_in(&c, "alice", PASSWORD).unwrap();
    owner
        .access(|s, _| {
            let cursor = s.node.reception_resume(ReceptionConsumer::Desktop).unwrap();
            let page = s
                .node
                .reception_page(cursor, None, ReceptionLimit::default())
                .unwrap();
            assert!(!page.receipts.is_empty());
            s.prepare_reads(cursor)?;
            assert!(s.include_arrivals(&page)?);
            assert_eq!(
                s.node.reception_resume(ReceptionConsumer::Desktop).unwrap(),
                cursor
            );
            Ok(())
        })
        .unwrap();
    owner.lock().unwrap();
    let owner = sign_in(&a, "alice", PASSWORD).unwrap();
    let unread = || {
        owner
            .inbox_page(false, None, Some(account.clone()))
            .unwrap()
            .selected
            .unwrap()
            .unread
    };
    assert_eq!(unread(), 1);
    assert_eq!(unread(), 1);
    phone
        .access(|s, _| {
            s.node
                .mark_account_message_seen_if(
                    DocumentConversation::Account(account.clone()),
                    id.clone(),
                    |commit| commit(),
                )
                .unwrap();
            Ok(())
        })
        .unwrap();
    owner.set_history_sync(true).unwrap();
    visible(&owner);
    visible(&phone);
    observe(&phone, &owner);
    observe(&owner, &phone);
    wait_for(|| unread() == 0);
    assert_eq!(owner.history(account, 2).unwrap()[0].id, id);
    phone.lock().unwrap();
    owner.lock().unwrap();
}

#[test]
fn offline_send_uses_stored_verified_routes_and_reconciles_on_return() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let alice = create(&a, "Alice");
    let bob = create(&b, "Bob");
    let first = alice.identity().unwrap().account_id;
    let second = bob.identity().unwrap().account_id;
    visible(&alice);
    visible(&bob);
    observe(&alice, &bob);
    observe(&bob, &alice);
    alice
        .send(second.clone(), "Before".into(), None, "a1".repeat(32))
        .unwrap();
    wait_for(|| bob.history(first.clone(), 3).unwrap().len() == 1);
    bob.send(first.clone(), "Reply".into(), None, "b1".repeat(32))
        .unwrap();
    wait_for(|| alice.history(second.clone(), 3).unwrap().len() == 2);
    alice.lock().unwrap();
    let alice = MobileSession::open(root(&a), PASSWORD.into(), None).unwrap();
    assert!(!alice.identity().unwrap().connected);
    // Only the test fixture permits loopback. The production host keeps its LAN policy.
    alice
        .access(|s, _| {
            s.node.initialize_physical_lan_only(false);
            Ok(())
        })
        .unwrap();
    let sent = alice
        .send(second.clone(), "Offline".into(), None, "a2".repeat(32))
        .unwrap();
    assert!(!alice.identity().unwrap().connected);
    let page = alice.message_window(second.clone(), None).unwrap();
    assert!(
        page.messages
            .iter()
            .any(|m| m.id == sent && !m.confirmed && m.mine)
    );
    assert_eq!(bob.history(first.clone(), 3).unwrap().len(), 2);
    assert!(
        alice
            .send("fe".repeat(16), "Unknown".into(), None, "a3".repeat(32))
            .is_err()
    );
    assert!(alice.draft("fe".repeat(16)).unwrap().text.is_empty());
    alice.lock().unwrap();
    let restored = MobileSession::open(root(&a), PASSWORD.into(), None).unwrap();
    assert_eq!(
        sent,
        restored
            .send(second.clone(), "Offline".into(), None, "a2".repeat(32))
            .unwrap()
    );
    restored
        .access(|s, _| {
            s.node.initialize_physical_lan_only(false);
            s.offline_routes()?;
            assert!(s.lan.is_none());
            Ok(())
        })
        .unwrap();
    assert!(
        !restored
            .inbox()
            .unwrap()
            .people
            .iter()
            .any(|person| person.nearby)
    );
    visible(&restored);
    observe(&restored, &bob);
    observe(&bob, &restored);
    wait_for(|| {
        bob.history(first.clone(), 5)
            .unwrap()
            .iter()
            .any(|m| m.id == sent)
    });
    wait_for(|| {
        restored
            .history(second.clone(), 5)
            .unwrap()
            .iter()
            .any(|m| m.id == sent && m.confirmed)
    });
    assert_eq!(bob.history(first, 5).unwrap().len(), 3);
    restored.lock().unwrap();
    bob.lock().unwrap();
}

#[test]
fn reactions_and_recalls_follow_the_exact_live_conversation_without_changing_the_draft() {
    use crate::chat::ReactionCount;
    fn read(phone: &MobileSession, account: &str, target: &str) -> Vec<ReactionCount> {
        let mut cursor = None;
        let mut rows = Vec::new();
        let mut restarted = false;
        for _ in 0..64 {
            let page = match phone.reaction_counts(account.into(), vec![target.into()], cursor) {
                Err(MobileError::Conflict) if !restarted => {
                    restarted = true;
                    cursor = None;
                    rows.clear();
                    continue;
                }
                other => other.unwrap(),
            };
            assert!(!page.pending || (page.next.is_some() && page.items.is_empty()));
            rows.extend(page.items);
            if page.next.is_none() {
                return rows;
            }
            cursor = page.next;
        }
        panic!("a single message must converge");
    }
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let alice = create(&a, "Alice");
    let bob = create(&b, "Bob");
    let first = alice.identity().unwrap().account_id;
    let second = bob.identity().unwrap().account_id;
    visible(&alice);
    visible(&bob);
    observe(&alice, &bob);
    observe(&bob, &alice);
    let id = alice
        .send(second.clone(), "original".into(), None, "1f".repeat(32))
        .unwrap();
    wait_for(|| {
        bob.history(first.clone(), 2)
            .unwrap()
            .iter()
            .any(|row| row.id == id && row.text == "original")
    });
    wait_for(|| {
        alice
            .history(second.clone(), 2)
            .unwrap()
            .iter()
            .any(|row| row.id == id && row.confirmed)
    });
    bob.save_draft(first.clone(), "later".into(), None).unwrap();
    assert!(bob.recall_text(first.clone(), id.clone()).is_err());
    assert!(
        bob.react_text(first.clone(), id.clone(), "bad".into(), false)
            .is_err()
    );
    assert!(
        bob.react_text(second.clone(), id.clone(), "👍".into(), false)
            .is_err()
    );
    assert!(
        bob.reaction_counts(first.clone(), vec![id.clone(); 65], None)
            .is_err()
    );
    assert!(
        bob.reaction_counts(first.clone(), vec![id.clone()], Some("x".repeat(4097)))
            .is_err()
    );
    let revision = bob
        .message_window(first.clone(), None)
        .unwrap()
        .history_revision;
    // This fixture supplies signed LAN observations itself. Refresh them
    // before each live control, including after expensive projection reads.
    observe(&bob, &alice);
    observe(&alice, &bob);
    bob.react_text(first.clone(), id.clone(), "👍".into(), false)
        .unwrap();
    assert!(
        bob.message_window(first.clone(), None)
            .unwrap()
            .history_revision
            > revision
    );
    let mine = read(&bob, &first, &id);
    assert_eq!(mine.len(), 1);
    assert!(mine[0].mine && mine[0].count == 1 && mine[0].emoji == "👍");
    wait_for(|| {
        read(&alice, &second, &id)
            .iter()
            .any(|r| !r.mine && r.id == id && r.count == 1)
    });
    observe(&bob, &alice);
    observe(&alice, &bob);
    bob.react_text(first.clone(), id.clone(), "👍".into(), true)
        .unwrap();
    assert!(read(&bob, &first, &id).is_empty());
    wait_for(|| read(&alice, &second, &id).is_empty());
    observe(&alice, &bob);
    observe(&bob, &alice);
    alice.recall_text(second.clone(), id.clone()).unwrap();
    let my_row = alice.history(second.clone(), 1).unwrap().pop().unwrap();
    assert!(my_row.recalled && my_row.text.is_empty());
    wait_for(|| {
        bob.history(first.clone(), 1)
            .unwrap()
            .last()
            .is_some_and(|row| row.recalled && row.text.is_empty())
    });
    assert!(
        bob.react_text(first.clone(), id.clone(), "👍".into(), false)
            .is_err()
    );
    assert!(
        bob.find_messages(first.clone(), "original".into())
            .unwrap()
            .ids
            .is_empty()
    );
    assert_eq!(bob.draft(first).unwrap().text, "later");
    bob.lock().unwrap();
    alice.lock().unwrap();
    let alice = MobileSession::open(root(&a), PASSWORD.into(), None).unwrap();
    assert!(alice.message_window(second, Some(id)).unwrap().messages[0].recalled);
    alice.lock().unwrap();
}

#[test]
fn offline_self_reaction_and_recall_leave_independent_copies_alone() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Me");
    let account = phone.identity().unwrap().account_id;
    let id = phone
        .send(account.clone(), "saved".into(), None, "cf".repeat(32))
        .unwrap();
    phone.favorite_text(account.clone(), id.clone()).unwrap();
    phone
        .save_draft(account.clone(), "new".into(), Some(id.clone()))
        .unwrap();
    let before = phone
        .message_window(account.clone(), None)
        .unwrap()
        .history_revision;
    phone
        .react_text(account.clone(), id.clone(), "🎉".into(), false)
        .unwrap();
    assert!(
        phone
            .message_window(account.clone(), None)
            .unwrap()
            .history_revision
            > before
    );
    let mut cursor = None;
    let mut items = Vec::new();
    for _ in 0..24 {
        let page = phone
            .reaction_counts(account.clone(), vec![id.clone()], cursor)
            .unwrap();
        items.extend(page.items);
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none());
    assert_eq!(items.len(), 1);
    assert!(items[0].mine && items[0].emoji == "🎉");
    phone
        .react_text(account.clone(), id.clone(), "🎉".into(), true)
        .unwrap();
    phone.recall_text(account.clone(), id.clone()).unwrap();
    let row = phone
        .message_window(account.clone(), Some(id.clone()))
        .unwrap()
        .messages
        .pop()
        .unwrap();
    assert!(row.recalled && row.unavailable && row.text.is_empty());
    assert!(
        phone
            .find_messages(account.clone(), "saved".into())
            .unwrap()
            .ids
            .is_empty()
    );
    assert!(phone.favorite_text(account.clone(), id).is_err());
    assert_eq!(phone.favorites("saved".into(), 0).unwrap().items.len(), 1);
    assert_eq!(phone.draft(account).unwrap().text, "new");
    assert!(!phone.identity().unwrap().connected);
    phone.lock().unwrap();
}

#[test]
fn a_contact_card_uses_signed_profile_fields_and_keeps_the_private_label_separate() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let phone = create(&a, "Reader");
    let peer = create(&b, "Writer");
    let id = peer.identity().unwrap().account_id;
    let me = phone.identity().unwrap().account_id;
    let mut public = peer.my_profile().unwrap();
    public.display_name = "Ada".into();
    public.bio = "Coffee\n协作".into();
    public.avatar = Some("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==".into());
    let saved = peer.save_my_profile(public).unwrap();
    assert!(phone.contact_profile(id.clone()).is_err());
    assert!(phone.contact_profile("invalid".into()).is_err());
    visible(&phone);
    visible(&peer);
    observe(&phone, &peer);
    observe(&peer, &phone);
    peer.send(me, "hello".into(), None, "c9".repeat(32))
        .unwrap();
    wait_for(|| {
        phone
            .history(id.clone(), 1)
            .is_ok_and(|rows| !rows.is_empty())
    });
    wait_for(|| {
        phone
            .contact_profile(id.clone())
            .is_ok_and(|p| p.bio == saved.bio && p.avatar == saved.avatar)
    });
    let selected = phone
        .inbox_page(false, None, Some(id.clone()))
        .unwrap()
        .selected
        .unwrap();
    phone
        .edit_contact(id.clone(), selected.label.unwrap(), true, "My label".into())
        .unwrap();
    phone.disconnect().unwrap();
    let card = phone.contact_profile(id.clone()).unwrap();
    assert_eq!(card.account_id, id);
    assert_eq!(card.display_name.as_deref(), Some("Ada"));
    assert_eq!(card.bio, saved.bio);
    assert_eq!(card.avatar, saved.avatar);
    assert_eq!(
        phone
            .inbox_page(false, None, Some(id.clone()))
            .unwrap()
            .selected
            .unwrap()
            .name,
        "My label"
    );
    phone.lock().unwrap();
    assert!(matches!(
        phone.contact_profile(id.clone()),
        Err(MobileError::Locked)
    ));
    let offline = MobileSession::open(root(&a), PASSWORD.into(), None).unwrap();
    assert_eq!(offline.contact_profile(id).unwrap(), card);
}

#[test]
fn contact_edits_follow_explicit_sibling_consent_without_history() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = create(&first, "Owner");
    let source = visible(&owner);
    let code = owner
        .start_linking_with_sync("alice".into(), PASSWORD.into(), false)
        .unwrap();
    join(&attempt(&second, &source), &source, &code, false).unwrap();
    let phone = sign_in(&second, "alice", PASSWORD).unwrap();
    let account = "cc".repeat(16);
    let key = format!("favorite:{account}");
    let read = |device: &MobileSession| {
        device
            .access(|s, _| {
                Ok(s.node
                    .account_preference(mesh_talk_core::node::SyncCategory::Contacts, &key))
            })
            .unwrap()
    };
    for device in [&phone, &owner] {
        device.set_history_sync(false).unwrap();
        device
            .set_sync_category(SyncOption::Appearance, true)
            .unwrap();
        device
            .set_sync_category(SyncOption::Contacts, false)
            .unwrap();
        device
            .save_draft(account.clone(), "private".into(), None)
            .unwrap();
    }
    phone
        .edit_contact(
            account.clone(),
            ContactLabel::default(),
            true,
            "Sister".into(),
        )
        .unwrap();
    let edited = read(&phone).unwrap();
    visible(&phone);
    observe(&owner, &phone);
    observe(&phone, &owner);
    owner.set_sync_category(SyncOption::Contacts, true).unwrap();
    // Wait for another category to traverse this same route. Checking the
    // absence of an unshared pin before a round starts proves nothing.
    phone
        .set_appearance(
            phone.identity().unwrap().account_id,
            AppearanceField::Language,
            Some("ko".into()),
        )
        .unwrap();
    wait_for(|| owner.appearance().unwrap().language.as_deref() == Some("ko"));
    assert!(read(&owner).is_none());
    phone.set_sync_category(SyncOption::Contacts, true).unwrap();
    wait_for(|| read(&owner).as_ref() == Some(&edited));
    let person = owner
        .inbox_page(false, None, Some(account.clone()))
        .unwrap()
        .selected
        .unwrap();
    assert_eq!(person.name, "Sister");
    assert!(person.label.as_ref().unwrap().pinned);
    owner
        .edit_contact(account.clone(), person.label.unwrap(), false, String::new())
        .unwrap();
    wait_for(|| read(&phone).is_some_and(|row| row.value.is_none()));
    assert_eq!(
        phone.edit_contact(
            account,
            ContactLabel {
                pinned: true,
                alias: Some("Sister".into()),
                revision: edited.revision,
                device_id: edited.device_id,
            },
            false,
            "stale".into(),
        ),
        Err(MobileError::Conflict)
    );
    assert!(!phone.device_overview().unwrap().history_enabled);
    owner.lock().unwrap();
    phone.lock().unwrap();
}

#[test]
fn linked_call_history_waits_for_consent_and_restores_a_call_only_chat() {
    use crate::{CallDetails, CallResult};
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let c = tempfile::tempdir().unwrap();
    let owner = create(&a, "Alice");
    let source = visible(&owner);
    let code = owner
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&b, &source), &source, &code, false).unwrap();
    let phone = sign_in(&b, "alice", PASSWORD).unwrap();
    let peer = create(&c, "Bob");
    visible(&peer);
    observe(&owner, &peer);
    let bob = peer.identity().unwrap();
    let read = || phone.message_window(bob.account_id.clone(), None).unwrap();
    let call = owner
        .checkpoint_call(CallDetails {
            account: bob.account_id.clone(),
            device: bob.device_id.clone(),
            call_id: "one-call".into(),
            started_ms: 42,
            outgoing: false,
            video: false,
        })
        .unwrap();
    owner.finish_call(call, 19, true).unwrap();
    let account = owner.identity().unwrap().account_id;
    owner
        .set_appearance(account, AppearanceField::Language, Some("ja".into()))
        .unwrap();
    visible(&phone);
    observe(&owner, &phone);
    observe(&phone, &owner);
    // Show a live document exchange under a different policy before
    // checking the absence of history. A disconnected phone proves little.
    wait_for(|| phone.appearance().unwrap().language.as_deref() == Some("ja"));
    assert!(!phone.device_overview().unwrap().history_enabled);
    assert!(read().calls.is_empty());
    phone.set_history_sync(true).unwrap();
    wait_for(|| !read().calls.is_empty());
    let page = read();
    assert!(page.messages.is_empty());
    assert_eq!(page.calls.len(), 1);
    assert!(matches!(page.calls[0].result, CallResult::Interrupted));
    assert_eq!(page.calls[0].seconds, Some(19));
    assert!(!page.calls[0].outgoing && !page.calls[0].video);
    assert!(phone.inbox().unwrap().people.iter().any(|person| {
        person.account_id == bob.account_id && person.has_history && person.unread == 0
    }));
    phone.lock().unwrap();
    owner.lock().unwrap();
    peer.lock().unwrap();
}

#[test]
fn call_history_keeps_a_private_checkpoint_and_rejects_stale_completion() {
    use crate::{CallDetails, CallResult};
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let phone = create(&a, "Alice");
    let peer = create(&b, "Bob");
    let me = phone.identity().unwrap();
    let other = peer.identity().unwrap();
    visible(&phone);
    visible(&peer);
    observe(&phone, &peer);
    let details = |id: &str, started_ms| CallDetails {
        account: other.account_id.clone(),
        device: other.device_id.clone(),
        call_id: id.into(),
        started_ms,
        outgoing: true,
        video: true,
    };
    let page = || {
        phone
            .message_window(other.account_id.clone(), None)
            .unwrap()
    };
    let mut forged = details("unknown", 7);
    forged.device = me.device_id;
    assert!(phone.checkpoint_call(forged).is_err());
    let listed = || {
        phone
            .inbox()
            .unwrap()
            .people
            .into_iter()
            .any(|person| person.account_id == other.account_id && person.has_history)
    };
    assert!(!listed());
    let call = phone.checkpoint_call(details("connected", 10)).unwrap();
    assert!(listed());
    let pending = page();
    assert_eq!(pending.calls.len(), 1);
    assert!(matches!(pending.calls[0].result, CallResult::Interrupted));
    assert_eq!(pending.calls[0].seconds, None);
    assert!(pending.messages.is_empty());
    assert!(peer.finish_call(call.clone(), 7, false).is_err());
    phone.finish_call(call.clone(), 13, false).unwrap();
    assert!(phone.finish_call(call, 9, true).is_err());
    phone.failed_call(details("connected", 11)).unwrap();
    phone.failed_call(details("failed", 20)).unwrap();
    let received = page();
    assert_eq!(received.calls.len(), 2);
    assert_eq!(received.calls[0].seconds, Some(13));
    assert!(matches!(received.calls[0].result, CallResult::Completed));
    assert!(matches!(received.calls[1].result, CallResult::Failed));
    assert!(received.calls[0].outgoing && received.calls[0].video);
    assert!(
        peer.message_window(me.account_id.clone(), None)
            .unwrap()
            .calls
            .is_empty()
    );
    let late = phone.checkpoint_call(details("cleared", 30)).unwrap();
    phone
        .access(|s, _| {
            s.node
                .delete_account_contact_if(&me.account_id, &other.account_id, true, |commit| {
                    commit()
                })
                .unwrap();
            s.node
                .reopen_account_conversation_if(&me.account_id, &other.account_id, |commit| {
                    commit()
                })
                .unwrap();
            Ok(())
        })
        .unwrap();
    assert!(phone.finish_call(late, 12, false).is_err());
    assert!(page().calls.is_empty());
    assert!(!listed());
    let lost = phone.checkpoint_call(details("interrupted", 40)).unwrap();
    phone.lock().unwrap();
    let reopened = MobileSession::open(root(&a), PASSWORD.into(), None).unwrap();
    assert!(reopened.finish_call(lost, 10, false).is_err());
    let after = reopened.message_window(other.account_id, None).unwrap();
    assert_eq!(after.calls.len(), 1);
    assert!(matches!(after.calls[0].result, CallResult::Interrupted));
    assert_eq!(after.calls[0].seconds, None);
    reopened.lock().unwrap();
    peer.lock().unwrap();
}

#[test]
fn live_calls_bind_each_signal_to_the_verified_device_without_chat_history() {
    use crate::DirectSignal;
    use std::sync::mpsc;

    struct Wake(mpsc::SyncSender<()>);
    impl MobileChanges for Wake {
        fn changed(&self) {
            let _ = self.0.try_send(());
        }
        fn devices_changed(&self) {}
        fn files_changed(&self) {}
    }

    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let caller = create(&a, "Alice");
    let callee = create(&b, "Bob");
    let me = caller.identity().unwrap();
    let peer = callee.identity().unwrap();
    assert!(caller.call_targets(peer.account_id.clone()).is_err());
    visible(&caller);
    visible(&callee);
    observe(&caller, &callee);
    observe(&callee, &caller);
    let targets = caller.call_targets(peer.account_id.clone()).unwrap();
    assert_eq!(targets, std::slice::from_ref(&peer.device_id));
    let offer = || DirectSignal::Offer {
        sdp: "v=0\r\n".into(),
        video: false,
        acknowledge: true,
        select_before_media: true,
        whiteboard: true,
    };
    let id = "call-17".to_owned();
    assert!(
        caller
            .begin_call_signal(
                me.account_id.clone(),
                peer.device_id.clone(),
                id.clone(),
                offer()
            )
            .is_err()
    );
    let send = || {
        caller
            .begin_call_signal(
                peer.account_id.clone(),
                peer.device_id.clone(),
                id.clone(),
                offer(),
            )
            .unwrap()
    };
    let cancelled = send();
    cancelled.cancel();
    assert!(cancelled.finish().is_err());
    let (changed, wake) = mpsc::sync_channel(1);
    callee
        .access(|state, _| {
            state.observe(Arc::new(Wake(changed)));
            Ok(())
        })
        .unwrap();
    let pending = send();
    assert!(caller.identity().unwrap().connected);
    pending.finish().unwrap();
    assert!(pending.finish().is_err());
    let mut received = Vec::new();
    wait_for(|| {
        if wake.try_recv().is_ok() {
            received.extend(callee.inbox().unwrap().call_signals);
        }
        !received.is_empty()
    });
    assert_eq!(received.len(), 1);
    let event = &received[0];
    assert_eq!(event.device, me.device_id);
    assert_eq!(event.account, me.account_id);
    assert_eq!(event.call_id, id);
    assert_eq!(event.signal, offer());
    callee
        .begin_call_signal(
            me.account_id.clone(),
            me.device_id.clone(),
            id.clone(),
            DirectSignal::Request,
        )
        .unwrap()
        .finish()
        .unwrap();
    wait_for(|| {
        caller
            .inbox()
            .unwrap()
            .call_signals
            .iter()
            .any(|e| e.signal == DirectSignal::Request && e.device == peer.device_id)
    });
    assert!(
        caller
            .history(peer.account_id.clone(), 2)
            .unwrap()
            .is_empty()
    );
    let stale = send();
    caller.disconnect().unwrap();
    assert!(stale.finish().is_err());
    assert!(caller.inbox().unwrap().call_signals.is_empty());
    assert!(caller.call_targets(peer.account_id).is_err());
    caller.lock().unwrap();
    callee.lock().unwrap();
}
