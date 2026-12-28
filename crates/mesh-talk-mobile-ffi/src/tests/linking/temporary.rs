use super::{personal::observe, *};

fn rule(idle: Option<u32>, duration: Option<u32>, until: Option<u64>) -> TemporaryRule {
    TemporaryRule {
        idle_minutes: idle,
        duration_minutes: duration,
        until_ms: until,
    }
}

#[test]
fn temporary_rule_rejects_mixed_expired_or_out_of_range_inputs_before_creation() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    for invalid in [
        rule(None, None, None),
        rule(None, Some(0), None),
        rule(Some(0), None, None),
        rule(None, Some(525601), None),
        rule(Some(30), Some(20), None),
        rule(None, None, Some(1)),
        rule(Some(1), None, Some(u64::MAX)),
        rule(None, Some(20), Some(u64::MAX)),
        rule(None, None, Some(u64::MAX)),
    ] {
        assert!(matches!(
            phone.begin_temporary_group("Trip".into(), vec!["ab".repeat(16)], invalid),
            Err(MobileError::InvalidInput)
        ));
    }
    assert!(phone.groups(None).unwrap().items.is_empty());
    phone.lock().unwrap();
}

#[test]
fn temporary_group_discloses_the_rule_before_join_and_disappears_on_early_close() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = create(&first, "Alice");
    let peer = create(&second, "Bob");
    visible(&owner);
    visible(&peer);
    observe(&owner, &peer);
    observe(&peer, &owner);
    let bob = peer.identity().unwrap().account_id;
    let group = owner
        .begin_temporary_group(
            "Trip".into(),
            vec![bob.clone()],
            rule(Some(4320), Some(14400), None),
        )
        .unwrap()
        .finish()
        .unwrap();
    let before = owner.group_info(group.clone()).unwrap().temporary.unwrap();
    assert_eq!(before.idle_ms, Some(259200000));
    assert!(before.remaining_ms > 0 && before.remaining_ms <= 259200000);
    assert_eq!(
        before.hard_deadline_ms,
        Some(before.expires_at_ms + 7 * 86400000)
    );
    assert!(!before.fixed_pair);
    wait_for(|| {
        peer.group_info(group.clone()).is_ok_and(|row| {
            row.role == GroupRole::Invited
                && row
                    .temporary
                    .is_some_and(|t| t.expires_at_ms == before.expires_at_ms)
        })
    });
    assert!(peer.group_history(group.clone(), None).is_err());
    peer.group_action(
        group.clone(),
        peer.group_operation_id().unwrap(),
        GroupAction::Accept,
        None,
    )
    .unwrap();
    wait_for(|| {
        owner
            .group_members(group.clone())
            .is_ok_and(|rows| rows.iter().any(|m| m.account_id == bob))
    });
    assert!(
        owner
            .group_action(
                group.clone(),
                owner.group_operation_id().unwrap(),
                GroupAction::Transfer,
                Some(bob)
            )
            .is_err()
    );
    assert!(
        owner
            .save_group_draft(group.clone(), "Temporary".into(), None)
            .is_err()
    );
    assert!(
        owner
            .share_text(
                group.clone(),
                "External".into(),
                owner.group_operation_id().unwrap(),
            )
            .is_err()
    );
    let send = owner.group_operation_id().unwrap();
    owner
        .group_text(group.clone(), send.clone(), "Temporary".into(), None)
        .unwrap();
    wait_for(|| {
        peer.group_history(group.clone(), None)
            .is_ok_and(|p| p.messages.iter().any(|m| m.text == "Temporary"))
    });
    let row = peer
        .group_history(group.clone(), None)
        .unwrap()
        .messages
        .pop()
        .unwrap();
    assert!(
        peer.copy_messages(group.clone(), None, vec![row.id.clone()])
            .is_err()
    );
    assert!(
        peer.favorite_group_messages(group.clone(), None, vec![row.id])
            .is_err()
    );
    assert!(owner.group_draft(group.clone()).unwrap().text.is_empty());
    let deadline = peer
        .group_info(group.clone())
        .unwrap()
        .temporary
        .unwrap()
        .expires_at_ms;
    assert!(deadline > before.expires_at_ms);
    let end = owner.group_operation_id().unwrap();
    owner
        .group_action(group.clone(), end.clone(), GroupAction::Dissolve, None)
        .unwrap();
    wait_for(|| {
        owner
            .group_operation(group.clone(), end.clone())
            .is_ok_and(|r| r.state == OperationState::Committed)
    });
    wait_for(|| peer.groups(None).is_ok_and(|p| p.items.is_empty()));
    assert!(peer.group_history(group.clone(), None).is_err());
    assert!(
        peer.find_group_messages(group.clone(), "Temporary".into())
            .is_err()
    );
    assert!(
        owner
            .group_text(group.clone(), send, "Temporary".into(), None)
            .is_err()
    );
    owner.lock().unwrap();
    peer.lock().unwrap();
    let again = MobileSession::open(root(&second), PASSWORD.into(), None).unwrap();
    assert!(again.groups(None).unwrap().items.is_empty());
    assert!(again.group_info(group).is_err());
    again.lock().unwrap();
}
