use super::{personal::observe, *};
use crate::{GroupAction, GroupRole};

#[test]
fn shared_text_keeps_a_separate_draft_and_outstanding_request_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let own = phone.identity().unwrap().account_id;
    let pending = "13".repeat(32);
    phone
        .stage_send(own.clone(), "Queued earlier".into(), None, pending.clone())
        .unwrap();
    phone
        .save_draft(own.clone(), "Continue here".into(), None)
        .unwrap();
    let request = phone.group_operation_id().unwrap();
    let share =
        |p: &MobileSession, value: &str| p.share_text(own.clone(), value.into(), request.clone());
    assert!(share(&phone, "   ").is_err());
    assert!(share(&phone, &"界".repeat(2731)).is_err());
    assert!(share(&phone, "From another app").unwrap().is_none());
    assert!(
        phone
            .share_text(
                "1a".repeat(16),
                "No route".into(),
                phone.group_operation_id().unwrap()
            )
            .is_err()
    );
    phone.lock().unwrap();
    assert!(matches!(
        share(&phone, "From another app"),
        Err(MobileError::Locked)
    ));
    let reopened =
        MobileSession::open(dir.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap();
    assert!(share(&reopened, "From another app").unwrap().is_none());
    assert!(matches!(
        share(&reopened, "Different"),
        Err(MobileError::Conflict)
    ));
    let history = reopened.history(own.clone(), 12).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].text, "From another app");
    assert_eq!(
        reopened
            .pending_send(own.clone())
            .unwrap()
            .unwrap()
            .request_id,
        pending
    );
    assert_eq!(reopened.draft(own).unwrap().text, "Continue here");
}

#[test]
fn shared_text_uses_the_verified_group_and_does_not_consume_its_draft() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = create(&first, "Alice");
    let peer = create(&second, "Bob");
    visible(&owner);
    visible(&peer);
    observe(&owner, &peer);
    observe(&peer, &owner);
    let bob = peer.identity().unwrap().account_id;
    assert!(
        owner
            .share_text(
                bob.clone(),
                "Wrong device".into(),
                peer.group_operation_id().unwrap(),
            )
            .is_err()
    );
    let direct = owner.group_operation_id().unwrap();
    owner
        .share_text(bob.clone(), "Direct".into(), direct)
        .unwrap();
    let alice = owner.identity().unwrap().account_id;
    wait_for(|| {
        peer.history(alice.clone(), 4)
            .is_ok_and(|rows| rows.iter().any(|message| message.text == "Direct"))
    });
    let group = owner
        .begin_group("Books".into(), vec![bob.clone()])
        .unwrap()
        .finish()
        .unwrap();
    wait_for(|| {
        peer.group_info(group.clone())
            .is_ok_and(|g| g.role == GroupRole::Invited)
    });
    let share = |phone: &MobileSession, request: &str| {
        phone.share_text(group.clone(), "Reading list".into(), request.to_owned())
    };
    assert!(share(&peer, &peer.group_operation_id().unwrap()).is_err());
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
            .is_ok_and(|rows| rows.iter().any(|r| r.account_id == bob))
    });
    owner
        .save_group_draft(group.clone(), "My review".into(), None)
        .unwrap();
    assert!(share(&owner, &peer.group_operation_id().unwrap()).is_err());
    let operation = owner.group_operation_id().unwrap();
    for _ in 0..2 {
        assert_eq!(share(&owner, &operation).unwrap().unwrap().id, operation);
    }
    wait_for(|| {
        peer.group_history(group.clone(), None)
            .is_ok_and(|page| page.messages.iter().any(|row| row.text == "Reading list"))
    });
    assert_eq!(
        peer.group_history(group.clone(), None)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(owner.group_draft(group).unwrap().text, "My review");
    owner.lock().unwrap();
    peer.lock().unwrap();
}
