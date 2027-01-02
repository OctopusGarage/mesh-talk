use super::{personal::observe, *};
use crate::{GroupAction, GroupRole, OperationState};

#[test]
fn group_creation_and_account_replacement_do_not_share_commit_authority() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let phone = create(&first, "Current");
    let other = create(&second, "Other");
    visible(&phone);
    visible(&other);
    observe(&phone, &other);
    let target = other.identity().unwrap();
    let me = phone.identity().unwrap();
    let switch = phone
        .prepare_account_switch(target.account_id.clone(), target.device_id)
        .unwrap();
    // Hold the same reservation as a task inside authorization. There is
    // no timing dependency on the network handshake or task scheduler.
    let reservation = Arc::new(std::sync::atomic::AtomicBool::new(false));
    phone
        .access(|s, _| {
            s.group_creation = Arc::downgrade(&reservation);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        phone.switch_account(
            switch,
            me.account_id.clone(),
            PASSWORD.into(),
            String::new()
        ),
        Err(MobileError::Busy)
    );
    assert_eq!(phone.identity().unwrap().account_id, me.account_id);
    drop(reservation);
    phone.lock().unwrap();
    other.lock().unwrap();
}

#[test]
fn group_creation_invitation_and_account_messages_use_the_participant() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = create(&first, "Alice");
    let peer = create(&second, "Bob");
    let my_id = owner.identity().unwrap().account_id;
    let his_id = peer.identity().unwrap().account_id;
    assert!(
        owner
            .begin_group("Offline".into(), vec![his_id.clone()])
            .is_err()
    );
    visible(&owner);
    visible(&peer);
    observe(&owner, &peer);
    observe(&peer, &owner);
    assert!(
        owner
            .begin_group("  ".into(), vec![his_id.clone()])
            .is_err()
    );
    assert!(
        owner
            .begin_group("Self".into(), vec![my_id.clone()])
            .is_err()
    );
    assert!(owner.groups(None).unwrap().items.is_empty());
    // Navigation can be cancelled while the handle is travelling back
    // from the serial dispatcher. Even a reachable target must not start.
    let abandoned = owner
        .begin_group("Abandoned".into(), vec![his_id.clone()])
        .unwrap();
    abandoned.cancel();
    assert!(abandoned.finish().is_err());
    wait_for(|| {
        owner
            .access(|s, _| Ok(s.group_creation.upgrade().is_none()))
            .unwrap()
    });
    assert!(owner.groups(None).unwrap().items.is_empty());
    assert!(peer.groups(None).unwrap().items.is_empty());
    assert!(
        owner
            .begin_group("Repeated".into(), vec![his_id.clone(), his_id.clone()])
            .is_err()
    );
    let opening = owner
        .begin_group("Trip".into(), vec![his_id.clone()])
        .unwrap();
    let group = opening.finish().unwrap();
    assert!(opening.finish().is_err());
    let first_group = owner.groups(None).unwrap().items.pop().unwrap();
    assert_eq!(first_group.id, group);
    assert_eq!(first_group.role, GroupRole::Owner);
    wait_for(|| {
        peer.groups(None)
            .unwrap()
            .items
            .iter()
            .any(|row| row.id == group && row.role == GroupRole::Invited)
    });
    assert!(peer.group_history(group.clone(), None).is_err());
    assert!(
        peer.find_group_messages(group.clone(), "Trip".into())
            .is_err()
    );
    assert!(peer.mark_group_visible(group.clone(), vec![]).is_err());
    let op = peer.group_operation_id().unwrap();
    assert!(
        peer.group_text(group.clone(), op.clone(), "too soon".into(), None)
            .is_err()
    );
    let join = peer.group_operation_id().unwrap();
    let status = peer
        .group_action(group.clone(), join.clone(), GroupAction::Accept, None)
        .unwrap();
    assert_eq!(status.id, join);
    wait_for(|| {
        peer.groups(None)
            .unwrap()
            .items
            .iter()
            .any(|g| g.id == group && g.role == GroupRole::Member)
    });
    assert!(
        peer.group_action(
            group.clone(),
            peer.group_operation_id().unwrap(),
            GroupAction::Rename,
            Some("Mine".into())
        )
        .is_err()
    );
    wait_for(|| {
        owner
            .group_members(group.clone())
            .is_ok_and(|a| a.iter().any(|v| v.account_id == his_id))
    });
    peer.set_message_alerts(true).unwrap();
    let send = owner.group_operation_id().unwrap();
    let text = "Mont Blanc".to_owned();
    let result = owner
        .group_text(group.clone(), send.clone(), text.clone(), None)
        .unwrap();
    assert_eq!(result.id, send);
    assert_eq!(
        owner
            .group_text(group.clone(), send.clone(), text.clone(), None)
            .unwrap()
            .id,
        send
    );
    assert!(
        owner
            .group_text(group.clone(), send.clone(), "another".into(), None)
            .is_err()
    );
    wait_for(|| {
        owner
            .group_operation(group.clone(), send.clone())
            .unwrap()
            .state
            == OperationState::Committed
    });
    wait_for(|| {
        peer.group_history(group.clone(), None)
            .is_ok_and(|page| page.messages.iter().any(|r| r.text == text))
    });
    let incoming = peer.group_history(group.clone(), None).unwrap().messages;
    assert_eq!(incoming.len(), 1);
    assert!(!incoming[0].mine);
    assert!(incoming[0].author.is_some());
    let reply_to = incoming[0].id.clone();
    let mut alerts = Vec::new();
    wait_for(|| {
        alerts.extend(peer.inbox().unwrap().new_alerts);
        peer.group_info(group.clone())
            .unwrap()
            .first_unread
            .as_ref()
            == Some(&reply_to)
    });
    let unread = || peer.group_info(group.clone()).unwrap().unread;
    assert_eq!(alerts, std::slice::from_ref(&group));
    assert!(peer.inbox().unwrap().new_alerts.is_empty());
    assert_eq!(unread(), 1);
    assert!(peer.group_history(group.clone(), None).unwrap().messages[0].unread);
    assert_eq!(
        peer.copy_messages(group.clone(), None, vec![reply_to.clone()])
            .unwrap(),
        ["Mont Blanc"]
    );
    assert_eq!(unread(), 1);
    let matches = peer
        .find_group_messages(group.clone(), "BLANC".into())
        .unwrap();
    assert_eq!(matches.ids, std::slice::from_ref(&reply_to));
    assert_eq!(matches.coverage, 2_000);
    assert!(!matches.truncated);
    // Looking up exact context, a private-chat read with the same ID, and
    // a stale visible row have no read authority for this group.
    assert!(
        peer.mark_visible(group.clone(), vec![reply_to.clone()])
            .is_err()
    );
    peer.mark_group_visible(group.clone(), vec!["00".repeat(32)])
        .unwrap();
    assert_eq!(unread(), 1);
    peer.mark_group_visible(group.clone(), vec![reply_to.clone(), reply_to.clone()])
        .unwrap();
    assert_eq!(unread(), 0);
    assert!(peer.inbox().unwrap().active_alerts.is_empty());
    assert!(!peer.group_history(group.clone(), None).unwrap().messages[0].unread);
    peer.favorite_group_messages(group.clone(), None, vec![reply_to.clone()])
        .unwrap();
    assert!(
        peer.group_recall(
            group.clone(),
            peer.group_operation_id().unwrap(),
            reply_to.clone()
        )
        .is_err()
    );
    let before_reaction = owner
        .group_history(group.clone(), None)
        .unwrap()
        .history_revision;
    let reaction = peer.group_operation_id().unwrap();
    peer.group_react(
        group.clone(),
        reaction.clone(),
        reply_to.clone(),
        "👍".into(),
        false,
    )
    .unwrap();
    wait_for(|| {
        peer.group_operation(group.clone(), reaction.clone())
            .unwrap()
            .state
            == OperationState::Committed
    });
    wait_for(|| {
        let mut cursor = None;
        for _ in 0..32 {
            let Ok(page) =
                owner.group_reaction_counts(group.clone(), vec![reply_to.clone()], cursor)
            else {
                return false;
            };
            if page
                .items
                .iter()
                .any(|r| r.id == reply_to && r.emoji == "👍" && r.count == 1 && !r.mine)
            {
                return true;
            }
            if page.next.is_none() {
                break;
            }
            cursor = page.next;
        }
        false
    });
    assert_ne!(
        owner
            .group_history(group.clone(), None)
            .unwrap()
            .history_revision,
        before_reaction
    );
    peer.save_group_draft(group.clone(), "Meet here".into(), Some(reply_to.clone()))
        .unwrap();
    assert!(peer.draft(group.clone()).is_err());
    assert!(peer.group_history(my_id, None).is_err());
    assert!(
        peer.group_text(group.clone(), send.clone(), "Foreign ID".into(), None)
            .is_err()
    );
    assert_eq!(peer.group_draft(group.clone()).unwrap().text, "Meet here");
    let answer = peer.group_operation_id().unwrap();
    peer.group_text(
        group.clone(),
        answer,
        "Meet here".into(),
        Some(reply_to.clone()),
    )
    .unwrap();
    wait_for(|| {
        owner.group_history(group.clone(), None).is_ok_and(|page| {
            page.messages
                .iter()
                .any(|r| r.reply_to.as_ref() == Some(&reply_to) && !r.mine)
        })
    });
    assert!(peer.group_draft(group.clone()).unwrap().text.is_empty());
    owner
        .group_recall(
            group.clone(),
            owner.group_operation_id().unwrap(),
            reply_to.clone(),
        )
        .unwrap();
    wait_for(|| {
        peer.group_history(group.clone(), Some(reply_to.clone()))
            .is_ok_and(|page| {
                page.messages
                    .iter()
                    .any(|m| m.id == reply_to && m.recalled && m.text.is_empty())
            })
    });
    assert!(
        peer.copy_messages(group.clone(), None, vec![reply_to.clone()])
            .is_err()
    );
    assert!(
        peer.find_group_messages(group.clone(), "Blanc".into())
            .unwrap()
            .ids
            .is_empty()
    );
    assert_eq!(
        peer.favorites("Mont Blanc".into(), 0).unwrap().items.len(),
        1
    );
    peer.save_group_draft(group.clone(), "Later".into(), None)
        .unwrap();
    assert!(peer.group_operation("a".repeat(64), join).is_err());
    peer.lock().unwrap();
    owner.lock().unwrap();
    let peer = MobileSession::open(root(&second), PASSWORD.into(), None).unwrap();
    assert!(!peer.identity().unwrap().connected);
    peer.inbox().unwrap();
    assert_eq!(peer.group_info(group.clone()).unwrap().unread, 0);
    assert_eq!(
        peer.find_group_messages(group.clone(), "Meet".into())
            .unwrap()
            .ids
            .len(),
        1
    );
    assert_eq!(
        peer.group_history(group.clone(), None)
            .unwrap()
            .messages
            .len(),
        2
    );
    assert_eq!(peer.group_draft(group.clone()).unwrap().text, "Later");
    let offline = peer.group_operation_id().unwrap();
    peer.group_text(group.clone(), offline.clone(), "Later".into(), None)
        .unwrap();
    peer.save_group_draft(group.clone(), "Tomorrow".into(), None)
        .unwrap();
    // A lost completion, even with identical words, never consumes a later edit.
    peer.group_text(group.clone(), offline.clone(), "Later".into(), None)
        .unwrap();
    assert_eq!(peer.group_draft(group.clone()).unwrap().text, "Tomorrow");
    peer.lock().unwrap();
    let peer = MobileSession::open(root(&second), PASSWORD.into(), None).unwrap();
    assert_eq!(peer.group_draft(group.clone()).unwrap().text, "Tomorrow");
    assert_eq!(
        peer.group_operation(group.clone(), offline.clone())
            .unwrap()
            .id,
        offline
    );
    visible(&peer);
    wait_for(|| {
        peer.group_operation(group.clone(), offline.clone())
            .unwrap()
            .state
            == OperationState::Committed
    });
    // Journal commitment can precede publication of the readable history
    // prefix. Require the exact accepted event and a single visible copy.
    let accepted = peer
        .group_operation(group.clone(), offline)
        .unwrap()
        .primary_event
        .unwrap();
    wait_for(|| {
        peer.group_history(group.clone(), None).is_ok_and(|page| {
            page.messages
                .iter()
                .any(|r| r.id == accepted && r.text == "Later")
        })
    });
    let page = peer.group_history(group.clone(), None).unwrap();
    assert_eq!(
        page.messages.iter().filter(|r| r.text == "Later").count(),
        1
    );
    let own = peer.identity().unwrap().account_id;
    let copy = ForwardSelection {
        merged: false,
        operation_id: peer.forward_operation_id("1b".repeat(32)).unwrap(),
        source: group.clone(),
        anchor: Some(accepted.clone()),
        message_ids: vec![accepted],
        destination: own.clone(),
    };
    assert_eq!(peer.forward_text(copy).unwrap().accepted, 1);
    let note = peer.history(own.clone(), 1).unwrap().pop().unwrap();
    assert_eq!(note.text, "Later");
    let back = ForwardSelection {
        merged: false,
        operation_id: peer.forward_operation_id("2b".repeat(32)).unwrap(),
        source: own,
        anchor: None,
        message_ids: vec![note.id],
        destination: group.clone(),
    };
    let receipt = peer.forward_text(back.clone()).unwrap();
    assert_eq!(receipt.accepted + receipt.pending, 1);
    wait_for(|| {
        peer.group_history(group.clone(), None)
            .is_ok_and(|page| page.messages.iter().filter(|r| r.text == "Later").count() == 2)
    });
    assert_eq!(peer.forward_text(back).unwrap().accepted, 1);
    assert_eq!(peer.group_draft(group).unwrap().text, "Tomorrow");
    peer.lock().unwrap();
}

fn joined_group(
    a: &tempfile::TempDir,
    b: &tempfile::TempDir,
) -> (Arc<MobileSession>, Arc<MobileSession>, String) {
    let owner = create(a, "Owner");
    let phone = create(b, "Member");
    let account = phone.identity().unwrap().account_id;
    visible(&owner);
    visible(&phone);
    observe(&owner, &phone);
    observe(&phone, &owner);
    let group = owner
        .begin_group("Album".into(), vec![account.clone()])
        .unwrap()
        .finish()
        .unwrap();
    wait_for(|| {
        phone
            .group_info(group.clone())
            .is_ok_and(|g| g.role == GroupRole::Invited)
    });
    phone
        .group_action(
            group.clone(),
            phone.group_operation_id().unwrap(),
            GroupAction::Accept,
            None,
        )
        .unwrap();
    wait_for(|| {
        phone
            .group_info(group.clone())
            .is_ok_and(|g| g.role == GroupRole::Member)
    });
    wait_for(|| {
        owner
            .group_members(group.clone())
            .is_ok_and(|rows| rows.iter().any(|r| r.account_id == account))
    });
    (owner, phone, group)
}

#[test]
fn group_voice_rechecks_membership_and_keeps_the_meeting_out_of_direct_calls() {
    use crate::VoiceSignal;

    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, peer, group) = joined_group(&a, &b);
    let sender = owner.identity().unwrap();
    let member = peer.identity().unwrap();
    let meeting = "group-call".to_owned();
    let announce = || {
        owner.begin_voice_signal(
            group.clone(),
            meeting.clone(),
            member.device_id.clone(),
            VoiceSignal::Announce,
        )
    };
    wait_for(|| {
        owner
            .voice_targets(group.clone())
            .is_ok_and(|targets| targets.contains(&member.device_id))
    });
    assert_eq!(
        owner
            .voice_member(group.clone(), member.device_id.clone())
            .unwrap(),
        Some(member.account_id.clone())
    );
    let cancelled = announce().unwrap();
    cancelled.cancel();
    assert!(cancelled.finish().is_err());
    announce().unwrap().finish().unwrap();
    let mut calls = Vec::new();
    wait_for(|| {
        let inbox = peer.inbox().unwrap();
        assert!(inbox.call_signals.is_empty());
        calls.extend(inbox.voice_signals);
        !calls.is_empty()
    });
    assert_eq!(calls.len(), 1);
    let incoming = calls.pop().unwrap();
    assert_eq!(incoming.group, group);
    assert_eq!(incoming.meeting, meeting);
    assert_eq!(incoming.account, sender.account_id);
    assert_eq!(incoming.device, sender.device_id);
    assert_eq!(incoming.signal, VoiceSignal::Announce);
    peer.begin_voice_signal(
        group.clone(),
        meeting.clone(),
        sender.device_id.clone(),
        VoiceSignal::Join,
    )
    .unwrap()
    .finish()
    .unwrap();
    wait_for(|| {
        owner
            .inbox()
            .unwrap()
            .voice_signals
            .iter()
            .any(|frame| frame.device == member.device_id && frame.signal == VoiceSignal::Join)
    });
    let staged = announce().unwrap();
    owner
        .group_action(
            group.clone(),
            owner.group_operation_id().unwrap(),
            GroupAction::Remove,
            Some(member.account_id.clone()),
        )
        .unwrap();
    wait_for(|| {
        owner
            .voice_member(group.clone(), member.device_id.clone())
            .is_ok_and(|account| account.is_none())
    });
    assert!(staged.finish().is_err());
    assert!(announce().is_err());
    assert!(owner.voice_targets(group.clone()).unwrap().is_empty());
    peer.lock().unwrap();
    owner.lock().unwrap();
}

#[test]
fn group_metadata_uses_owner_revisions_and_keeps_removal_after_unlock() {
    use crate::{GroupField, GroupMetadata, GroupRoute, GroupUpdate};
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, member, group) = joined_group(&a, &b);
    // Publication acknowledges the signed append. As in the open chat, read
    // the current role first and wait for its bounded projection to catch up.
    #[track_caller]
    fn read(
        phone: &MobileSession,
        group: &str,
        ready: impl Fn(&GroupMetadata) -> bool,
    ) -> GroupMetadata {
        let mut observed = None;
        wait_for(|| {
            let info = phone.group_info(group.to_owned()).unwrap();
            if info.role == GroupRole::Unknown {
                assert_eq!(info.route, GroupRoute::Reconciling);
                return false;
            }
            assert!(matches!(info.role, GroupRole::Owner | GroupRole::Member));
            // A live control can invalidate the role between these two
            // session calls. Reopen through the role check, as the UI does.
            let current = match phone.group_metadata(group.to_owned()) {
                Err(MobileError::Unavailable) if phone.identity().unwrap().connected => {
                    return false;
                }
                result => result.unwrap(),
            };
            if current.query_pending || !ready(&current) {
                return false;
            }
            observed = Some(current);
            true
        });
        observed.unwrap()
    }
    let edit = |base: &GroupMetadata, field: GroupField, value: Option<&str>| GroupUpdate {
        account_id: base.account_id.clone(),
        device_id: base.device_id.clone(),
        group: group.clone(),
        expected_revision: match field {
            GroupField::Announcement => base.announcement.as_ref(),
            GroupField::Cover => base.cover.as_ref(),
        }
        .map(|v| v.revision.clone()),
        field,
        content: value.map(str::to_owned),
    };
    let first = read(&owner, &group, |info| info.can_edit);
    let member_view = read(&member, &group, |_| true);
    assert!(!owner.advance_offline_group(group.clone()).unwrap());
    assert!(!member_view.can_edit);
    assert!(
        member
            .publish_group_update(edit(&member_view, GroupField::Announcement, Some("no")))
            .is_err()
    );
    assert!(
        member
            .publish_group_update(edit(&first, GroupField::Announcement, Some("no")))
            .is_err()
    );
    for invalid in ["  ", "a\0b", &"界".repeat(1366)] {
        assert!(matches!(
            owner.publish_group_update(edit(&first, GroupField::Announcement, Some(invalid))),
            Err(MobileError::InvalidInput)
        ));
    }
    let text = "Start at ten\n十点出发";
    owner
        .publish_group_update(edit(&first, GroupField::Announcement, Some(text)))
        .unwrap();
    let published = read(&owner, &group, |info| info.announcement.is_some());
    assert_eq!(
        published.announcement.as_ref().unwrap().content.as_deref(),
        Some(text)
    );
    assert!(matches!(
        owner.publish_group_update(edit(&first, GroupField::Announcement, Some("old"))),
        Err(MobileError::Conflict)
    ));
    assert!(
        owner
            .publish_group_update(edit(
                &first,
                GroupField::Cover,
                Some("data:image/png;base64,broken")
            ))
            .is_err()
    );
    let cover = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    owner
        .publish_group_update(edit(&first, GroupField::Cover, Some(cover)))
        .unwrap();
    let updated = read(&owner, &group, |current| {
        current.can_edit && current.cover.is_some()
    });
    assert_eq!(
        updated.announcement.as_ref().unwrap().revision,
        published.announcement.as_ref().unwrap().revision
    );
    read(&member, &group, |current| {
        current
            .announcement
            .as_ref()
            .is_some_and(|value| value.content.as_deref() == Some(text))
            && current
                .cover
                .as_ref()
                .is_some_and(|value| value.content.as_deref() == Some(cover))
    });
    owner
        .publish_group_update(edit(&published, GroupField::Announcement, Some(text)))
        .unwrap();
    assert_eq!(read(&owner, &group, |_| true).announcement_history.len(), 1);
    owner
        .publish_group_update(edit(&published, GroupField::Announcement, None))
        .unwrap();
    read(&member, &group, |current| {
        current
            .announcement
            .as_ref()
            .is_some_and(|v| v.content.is_none())
    });
    let removed = read(&owner, &group, |_| true);
    assert_eq!(removed.announcement_history.len(), 2);
    assert_eq!(
        removed.cover.as_ref().unwrap().content.as_deref(),
        Some(cover)
    );
    owner.disconnect().unwrap();
    owner
        .publish_group_update(edit(&removed, GroupField::Cover, None))
        .unwrap();
    owner.lock().unwrap();
    let reopened = MobileSession::open(root(&a), PASSWORD.into(), None).unwrap();
    // Closing immediately after the offline append can leave the local
    // membership checkpoint stale. The directory must stay redacted. Only
    // selecting this group advances the local projection.
    let pending = reopened
        .groups(None)
        .unwrap()
        .items
        .into_iter()
        .find(|g| g.id == group)
        .unwrap();
    assert_eq!(pending.role, GroupRole::Unknown);
    assert!(pending.name.is_empty());
    assert!(reopened.group_metadata(group.clone()).is_err());
    for _ in 0..8 {
        if !reopened.advance_offline_group(group.clone()).unwrap() {
            break;
        }
    }
    assert!(!reopened.advance_offline_group(group.clone()).unwrap());
    let current = read(&reopened, &group, |_| true);
    assert!(current.cover.unwrap().content.is_none());
    assert!(current.announcement.unwrap().content.is_none());
    assert!(
        reopened
            .publish_group_update(edit(&published, GroupField::Announcement, Some("stale")))
            .is_err()
    );
}

#[test]
fn protected_group_text_cannot_be_downgraded_on_replay() {
    use crate::chat::Protection;
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, phone, group) = joined_group(&a, &b);
    let operation = owner.group_operation_id().unwrap();
    let text = "private group".to_owned();
    let mode = Some(Protection::Click);
    owner
        .save_composer(group.clone(), text.clone(), None, mode)
        .unwrap();
    let submit = |policy| {
        owner.group_composed(
            group.clone(),
            operation.clone(),
            text.clone(),
            None,
            None,
            policy,
        )
    };
    assert!(submit(None).is_err());
    assert_eq!(owner.group_draft(group.clone()).unwrap().protection, mode);
    submit(mode).unwrap();
    submit(mode).unwrap();
    assert!(submit(None).is_err());
    wait_for(|| {
        phone
            .group_history(group.clone(), None)
            .is_ok_and(|page| page.messages.iter().any(|m| m.protection == mode))
    });
    let rows = phone.group_history(group.clone(), None).unwrap().messages;
    let row = rows.iter().find(|m| m.protection == mode).unwrap();
    assert!(
        phone
            .set_follow_up(
                crate::FollowUpRef {
                    target: group.clone(),
                    message_id: row.id.clone()
                },
                true
            )
            .is_err()
    );
    assert!(row.text.is_empty() && row.unavailable);
    assert_eq!(
        phone
            .reveal_message(group.clone(), row.id.clone(), None)
            .unwrap()
            .body,
        text.as_bytes()
    );
    assert!(owner.group_draft(group).unwrap().text.is_empty());
    phone.lock().unwrap();
    owner.lock().unwrap();
}

#[test]
fn group_text_expiry_follows_the_operation_across_retries() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, phone, group) = joined_group(&a, &b);
    owner.set_text_expiry(group.clone(), Some(300_000)).unwrap();
    let request = owner.group_operation_id().unwrap();
    let deadline = owner
        .access(|s, _| Ok(s.node.expiry_now() + 300_000))
        .unwrap();
    let submit = |at| {
        owner.group_message(
            group.clone(),
            request.clone(),
            "group timer".into(),
            None,
            at,
        )
    };
    assert!(submit(None).is_err());
    submit(Some(deadline)).unwrap();
    owner.set_text_expiry(group.clone(), None).unwrap();
    submit(Some(deadline)).unwrap();
    assert!(submit(Some(deadline + 1)).is_err());
    wait_for(|| {
        phone.group_history(group.clone(), None).is_ok_and(|page| {
            page.messages
                .iter()
                .any(|m| m.text == "group timer" && m.expires_in_ms.is_some())
        })
    });
    assert_eq!(phone.text_expiry(group).unwrap(), None);
    phone.lock().unwrap();
    owner.lock().unwrap();
}

#[test]
fn muting_preserves_group_unread_and_only_alerts_for_explicit_mentions() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, phone, group) = joined_group(&a, &b);
    phone.set_message_alerts(true).unwrap();
    assert!(phone.set_group_muted("00".repeat(32), true).is_err());
    phone.set_group_muted(group.clone(), true).unwrap();
    assert!(phone.group_info(group.clone()).unwrap().muted);
    assert!(!owner.group_info(group.clone()).unwrap().muted);
    let mut alerts = Vec::new();
    for (index, text) in ["ordinary", "```text\n@Member\n```", "@member, ready?"]
        .iter()
        .enumerate()
    {
        owner
            .group_text(
                group.clone(),
                owner.group_operation_id().unwrap(),
                (*text).into(),
                None,
            )
            .unwrap();
        wait_for(|| {
            alerts.extend(phone.notification_inbox().unwrap().new_alerts);
            phone.group_info(group.clone()).unwrap().unread == (index + 1) as u32
        });
        let row = phone.group_info(group.clone()).unwrap();
        assert_eq!(row.attention, u32::from(index == 2));
        assert_eq!(alerts.len(), usize::from(index == 2));
        if index == 2 {
            assert!(phone.notification_target(group.clone()).unwrap().is_none());
        } else {
            assert!(phone.notification_target(group.clone()).is_err());
        }
    }
    assert_eq!(alerts, std::slice::from_ref(&group));
    let original = phone
        .group_info(group.clone())
        .unwrap()
        .first_unread
        .unwrap();
    phone.set_group_muted(group.clone(), false).unwrap();
    assert_eq!(phone.group_info(group.clone()).unwrap().attention, 3);
    assert!(phone.inbox().unwrap().new_alerts.is_empty());
    phone.set_group_muted(group.clone(), true).unwrap();
    phone.lock().unwrap();
    let phone = MobileSession::open(root(&b), PASSWORD.into(), None).unwrap();
    assert!(phone.notification_target(group.clone()).is_err());
    let row = phone.group_info(group.clone()).unwrap();
    assert!(row.muted);
    assert_eq!((row.unread, row.attention), (3, 1));
    assert_eq!(row.first_unread, Some(original));
    let mention = phone
        .group_history(group.clone(), None)
        .unwrap()
        .messages
        .into_iter()
        .find(|message| message.text.contains("ready?"))
        .unwrap();
    phone
        .mark_group_visible(group.clone(), vec![mention.id])
        .unwrap();
    let row = phone.group_info(group.clone()).unwrap();
    assert_eq!((row.unread, row.attention), (2, 0));
    phone.set_group_muted(group.clone(), false).unwrap();
    assert_eq!(phone.group_info(group).unwrap().attention, 2);
    phone.lock().unwrap();
    owner.lock().unwrap();
}

#[test]
fn protected_group_image_uses_the_same_reveal_gate_as_private_media() {
    use crate::chat::Protection;
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, phone, group) = joined_group(&a, &b);
    let bytes = hex::decode("89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63f8cfc0f01f00050001ff89993d1d0000000049454e44ae426082").unwrap();
    let upload = owner
        .begin_protected_image(group.clone(), "protected.png".into(), Protection::Click)
        .unwrap();
    upload.write_chunk(bytes.clone()).unwrap();
    owner.submit_file(upload).unwrap().unwrap();
    wait_for(|| {
        phone.group_history(group.clone(), None).is_ok_and(|page| {
            page.messages.iter().any(|m| {
                m.protection == Some(Protection::Click)
                    && m.unavailable
                    && m.attachment.is_none()
                    && phone
                        .reveal_message(group.clone(), m.id.clone(), None)
                        .is_ok_and(|r| r.image && r.body == bytes)
            })
        })
    });
    phone.lock().unwrap();
    owner.lock().unwrap();
}

#[test]
fn clear_local_history_only_removes_this_members_rows_and_still_accepts_new_messages() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, phone, group) = joined_group(&a, &b);
    let send = |text: &str| {
        owner
            .group_text(
                group.clone(),
                owner.group_operation_id().unwrap(),
                text.into(),
                None,
            )
            .unwrap();
        wait_for(|| {
            phone
                .group_history(group.clone(), None)
                .is_ok_and(|p| p.messages.iter().any(|m| m.text == text))
        });
    };
    send("before");
    let page = || phone.group_history(group.clone(), None).unwrap();
    let old = page();
    send("before confirmation");
    assert_eq!(
        phone.clear_local_history(
            group.clone(),
            old.history_revision,
            old.messages[0].id.clone()
        ),
        Err(MobileError::Conflict)
    );
    let current = page();
    assert_eq!(current.messages.len(), 2);
    phone
        .clear_local_history(
            group.clone(),
            current.history_revision,
            current.messages.last().unwrap().id.clone(),
        )
        .unwrap();
    assert!(page().messages.is_empty());
    assert_eq!(
        phone.group_info(group.clone()).unwrap().role,
        GroupRole::Member
    );
    assert_eq!(
        owner
            .group_history(group.clone(), None)
            .unwrap()
            .messages
            .len(),
        2
    );
    send("after");
    assert_eq!(page().messages.len(), 1);
    phone.lock().unwrap();
    owner.lock().unwrap();
}

#[test]
fn group_sticker_search_uses_the_visible_label_and_exact_received_id() {
    use crate::tests::attachments::{SUN_STICKER, sticker_png};
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, phone, group) = joined_group(&a, &b);
    let upload = owner
        .begin_file(group.clone(), SUN_STICKER.into(), true)
        .unwrap();
    upload.write_chunk(sticker_png()).unwrap();
    owner.submit_file(upload).unwrap().unwrap();
    let received = || {
        phone
            .group_history(group.clone(), None)
            .ok()?
            .messages
            .into_iter()
            .find(|row| {
                row.attachment
                    .as_ref()
                    .is_some_and(|card| card.sticker.is_some())
            })
    };
    wait_for(|| received().is_some());
    let row = received().unwrap();
    let find = |query: &str| {
        phone
            .find_group_messages(group.clone(), query.into())
            .unwrap()
            .ids
    };
    let reference = crate::FollowUpRef {
        target: group.clone(),
        message_id: row.id.clone(),
    };
    phone.set_follow_up(reference.clone(), true).unwrap();
    assert!(
        phone
            .follow_up_target(reference.clone())
            .unwrap()
            .person
            .is_none()
    );
    let flagged = phone.follow_ups(0).unwrap().items.pop().unwrap();
    assert!(flagged.attachment && flagged.preview.is_some());
    assert!(!flagged.preview.unwrap().contains("mt-sticker"));
    phone.set_follow_up(reference, false).unwrap();
    assert_eq!(find("早安"), std::slice::from_ref(&row.id));
    assert_eq!(find("🖼️"), [row.id]);
    assert!(find("mt-sticker").is_empty());
    phone.lock().unwrap();
    owner.lock().unwrap();
}

#[test]
fn group_image_can_be_previewed_and_forwarded_once_to_self() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, phone, group) = joined_group(&a, &b);
    let account = phone.identity().unwrap().account_id;
    let image = hex::decode("89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63f8cfc0f01f00050001ff89993d1d0000000049454e44ae426082").unwrap();
    let upload = owner
        .begin_file(group.clone(), "star.png".into(), true)
        .unwrap();
    upload.write_chunk(image.clone()).unwrap();
    let submission = owner.submit_file(upload).unwrap().unwrap();
    wait_for(|| {
        let status = owner
            .group_operation(group.clone(), submission.id.clone())
            .unwrap();
        assert!(
            !matches!(
                status.state,
                OperationState::Rejected | OperationState::Cancelled | OperationState::Attention
            ),
            "{:?}",
            status.state
        );
        status.state == OperationState::Committed
    });
    let mut received = None;
    wait_for(|| {
        received = phone
            .group_history(group.clone(), None)
            .ok()
            .and_then(|page| {
                page.messages.into_iter().find(|m| {
                    m.attachment
                        .as_ref()
                        .is_some_and(|f| f.media && f.forwardable)
                })
            });
        received.is_some()
    });
    let message = received.unwrap().id;
    wait_for(|| {
        phone
            .attachment_status(group.clone(), message.clone())
            .is_ok_and(|s| s.ready)
    });
    let preview = phone
        .attachment_preview(group.clone(), message.clone())
        .unwrap();
    assert!(!preview.is_empty());
    let request = ForwardSelection {
        operation_id: phone.forward_operation_id("b7".repeat(32)).unwrap(),
        source: group,
        anchor: None,
        message_ids: vec![message],
        destination: account.clone(),
        merged: false,
    };
    assert!(
        phone
            .forward_attachment(ForwardSelection {
                merged: true,
                ..request.clone()
            })
            .is_err()
    );
    for _ in 0..2 {
        assert_eq!(
            phone.forward_attachment(request.clone()).unwrap().accepted,
            1
        );
    }
    let copies = phone.history(account.clone(), 4).unwrap();
    assert_eq!(copies.len(), 1);
    let stream = phone.export_file(account, copies[0].id.clone()).unwrap();
    assert_eq!(stream.read_chunk().unwrap(), image);
    phone.lock().unwrap();
    owner.lock().unwrap();
}

#[test]
fn invalid_or_retired_group_creation_never_publishes_a_local_group() {
    let first = tempfile::tempdir().unwrap();
    let owner = create(&first, "Alice");
    visible(&owner);
    let other = "0".repeat(32);
    assert!(owner.begin_group("Trip".into(), vec![]).is_err());
    assert!(
        owner
            .begin_group("Unbound".into(), vec![other.clone()])
            .unwrap()
            .finish()
            .is_err()
    );
    let attempt = owner.begin_group("Retired".into(), vec![other]).unwrap();
    attempt.cancel();
    owner.lock().unwrap();
    assert!(attempt.finish().is_err());
    assert!(owner.groups(None).is_err());
    let reopened = MobileSession::open(root(&first), PASSWORD.into(), None).unwrap();
    assert!(reopened.groups(None).unwrap().items.is_empty());
    reopened.lock().unwrap();
}

#[test]
fn group_on_a_linked_device_uses_the_owner_account_without_a_second_membership() {
    let one = tempfile::tempdir().unwrap();
    let two = tempfile::tempdir().unwrap();
    let three = tempfile::tempdir().unwrap();
    let desktop = create(&one, "Alice");
    let source = visible(&desktop);
    let code = desktop
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&two, &source), &source, &code, true).unwrap();
    let phone = sign_in(&two, "alice", PASSWORD).unwrap();
    let bob = create(&three, "Bob");
    visible(&phone);
    visible(&bob);
    for (a, b) in [(&desktop, &phone), (&desktop, &bob), (&phone, &bob)] {
        observe(a, b);
        observe(b, a);
    }
    let id = desktop
        .begin_group("Snow".into(), vec![bob.identity().unwrap().account_id])
        .unwrap()
        .finish()
        .unwrap();
    wait_for(|| {
        phone
            .groups(None)
            .unwrap()
            .items
            .iter()
            .any(|g| g.id == id && g.role == GroupRole::Owner)
    });
    let op = phone.group_operation_id().unwrap();
    let result = phone
        .group_action(
            id.clone(),
            op.clone(),
            GroupAction::Rename,
            Some("Winter".into()),
        )
        .unwrap();
    assert_eq!(result.id, op);
    wait_for(|| desktop.group_info(id.clone()).unwrap().name == "Winter");
    wait_for(|| {
        phone.group_operation(id.clone(), op.clone()).unwrap().state == OperationState::Committed
    });
    let members = desktop.group_members(id.clone()).unwrap();
    assert_eq!(
        members.iter().filter(|member| member.self_account).count(),
        1
    );
    assert!(
        members
            .iter()
            .any(|member| member.owner && member.self_account)
    );
    phone.lock().unwrap();
    desktop.lock().unwrap();
    bob.lock().unwrap();
}

#[test]
fn an_android_folder_extracts_through_the_desktop_save_path_for_another_group_member() {
    use mesh_talk_core::eventlog::{ConversationId, EventId};
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let output = tempfile::tempdir().unwrap();
    let (owner, phone, group) = joined_group(&a, &b);
    let upload = owner
        .begin_folder(group.clone(), "Project".into(), 3)
        .unwrap();
    upload
        .folder_entry(vec!["docs".into()], true, None)
        .unwrap();
    upload.finish_entry().unwrap();
    upload
        .folder_entry(vec!["docs".into(), "notes.txt".into()], false, Some(7))
        .unwrap();
    upload.write_chunk(b"hello".to_vec()).unwrap();
    upload.write_chunk(b"!!".to_vec()).unwrap();
    upload.finish_entry().unwrap();
    upload
        .folder_entry(vec!["empty".into()], true, None)
        .unwrap();
    upload.finish_entry().unwrap();
    let submitted = owner.submit_file(upload).unwrap().unwrap();
    wait_for(|| {
        let status = owner
            .group_operation(group.clone(), submitted.id.clone())
            .unwrap();
        assert!(!matches!(
            status.state,
            OperationState::Rejected | OperationState::Cancelled | OperationState::Attention
        ));
        status.state == OperationState::Committed
    });
    let mut received = None;
    wait_for(|| {
        received = phone
            .group_history(group.clone(), None)
            .ok()
            .and_then(|page| {
                page.messages.into_iter().find(|row| {
                    row.attachment.as_ref().is_some_and(|card| {
                        card.encrypted
                            && card.name == "Project.tar"
                            && card.mime == "application/x-mesh-talk-directory-tar"
                    })
                })
            });
        received.is_some()
    });
    let message = received.unwrap().id;
    if matches!(
        phone
            .attachment_status(group.clone(), message.clone())
            .unwrap()
            .consent,
        crate::chat::attachments::FileConsent::Ask
    ) {
        phone
            .decide_file(group.clone(), message.clone(), true)
            .unwrap();
    }
    wait_for(|| {
        phone
            .attachment_status(group.clone(), message.clone())
            .is_ok_and(|s| s.ready)
    });
    let summary = phone
        .transfer_page(group.clone(), None)
        .unwrap()
        .items
        .pop()
        .unwrap();
    assert_eq!(summary.id, message);
    assert!(summary.status.unwrap().ready && !summary.mine && summary.delivery.is_none());
    phone
        .favorite_attachment(group.clone(), message.clone())
        .unwrap();
    let snapshot = phone
        .favorites(String::new(), 0)
        .unwrap()
        .items
        .pop()
        .unwrap();
    let selected = crate::FavoriteAttachmentRef {
        query: String::new(),
        offset: 0,
        version: snapshot.version,
        message_id: message.clone(),
    };
    assert!(phone.favorite_attachment_status(selected).unwrap().ready);
    let channel = ConversationId::new(hex::decode(group).unwrap().try_into().unwrap());
    let id = EventId::new(hex::decode(message).unwrap().try_into().unwrap());
    let saved = phone
        .access(|s, _| {
            let page = s.node.channel_history_window(channel, id).unwrap().unwrap();
            let row = page.messages.iter().find(|row| row.id == id).unwrap();
            let file = row.file.as_ref().unwrap();
            Ok(s.node
                .save_file_into_dir(file.file_conv, output.path())
                .unwrap())
        })
        .unwrap();
    assert_eq!(
        std::fs::read(saved.join("docs/notes.txt")).unwrap(),
        b"hello!!"
    );
    assert!(saved.join("empty").is_dir());
    owner.lock().unwrap();
    phone.lock().unwrap();
}
