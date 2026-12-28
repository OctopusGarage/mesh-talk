use super::{personal::observe, *};
use crate::chat::{ContactAccess, PermissionAction, PermissionReview, PersonalPolicy, ReplyAccess};

fn review(policy: &PersonalPolicy, id: Option<&str>) -> PermissionReview {
    PermissionReview {
        account_id: policy.account_id.clone(),
        device_id: policy.device_id.clone(),
        approved_only: policy.approved_only,
        contact: id.map(|id| {
            policy
                .rules
                .iter()
                .find(|r| r.account_id == id)
                .cloned()
                .unwrap_or_else(|| ContactAccess {
                    account_id: id.into(),
                    name: String::new(),
                    reply: None,
                    blocked: false,
                })
        }),
    }
}

#[test]
fn personal_permissions_recheck_identity_and_survive_offline_without_spending_history() {
    use PermissionAction::*;
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let phone = create(&a, "Alice");
    let sender = create(&b, "Bob");
    assert!(phone.personal_policy().is_err());
    visible(&phone);
    visible(&sender);
    observe(&phone, &sender);
    observe(&sender, &phone);
    let me = phone.identity().unwrap().account_id;
    let peer = sender.identity().unwrap().account_id;
    let target = Some(peer.as_str());
    let initial = phone.personal_policy().unwrap();
    assert!(initial.rules.is_empty());
    assert!(!initial.approved_only);
    assert!(
        phone
            .update_personal_permission(review(&initial, Some(&me)), Block, true)
            .is_err()
    );
    assert!(
        phone
            .update_personal_permission(review(&initial, Some(&"ed".repeat(16))), Reply, true)
            .is_err()
    );
    let other = sender.personal_policy().unwrap();
    assert!(
        phone
            .update_personal_permission(review(&other, None), ApprovedOnly, true)
            .is_err()
    );
    let restricted = phone
        .update_personal_permission(review(&initial, None), ApprovedOnly, true)
        .unwrap();
    assert!(restricted.approved_only);
    let stale = review(&initial, target);
    assert!(matches!(
        phone.update_personal_permission(stale, Block, true),
        Err(MobileError::Conflict)
    ));
    let granted = phone
        .update_personal_permission(review(&restricted, target), Reply, true)
        .unwrap();
    assert_eq!(granted.rules.len(), 1);
    assert_eq!(granted.rules[0].reply, Some(ReplyAccess::Manual));
    sender
        .send(me.clone(), "permitted".into(), None, "f3".repeat(32))
        .unwrap();
    wait_for(|| {
        phone
            .history(peer.clone(), 3)
            .is_ok_and(|rows| rows.iter().any(|r| r.text == "permitted"))
    });
    let blocked = phone
        .update_personal_permission(review(&granted, target), Block, true)
        .unwrap();
    assert!(blocked.rules[0].blocked);
    assert_eq!(blocked.rules[0].reply, Some(ReplyAccess::Manual));
    assert!(matches!(
        phone.update_personal_permission(review(&granted, target), Reply, false),
        Err(MobileError::Conflict)
    ));
    phone.disconnect().unwrap();
    assert_eq!(phone.personal_policy().unwrap(), blocked);
    assert_eq!(phone.history(peer.clone(), 3).unwrap().len(), 1);
    assert!(!phone.identity().unwrap().connected);
    let revoked = phone
        .update_personal_permission(review(&blocked, target), Reply, false)
        .unwrap();
    assert!(revoked.rules[0].blocked);
    assert_eq!(revoked.rules[0].reply, None);
    phone.lock().unwrap();
    let phone = MobileSession::open(root(&a), PASSWORD.into(), None).unwrap();
    assert_eq!(phone.personal_policy().unwrap(), revoked);
    let allow = phone
        .update_personal_permission(review(&revoked, target), Block, false)
        .unwrap();
    assert!(allow.rules.is_empty());
    assert!(
        phone
            .update_personal_permission(review(&allow, target), Reply, true)
            .is_err()
    );
    let all = phone
        .update_personal_permission(review(&allow, None), ApprovedOnly, false)
        .unwrap();
    assert_eq!(all, initial);
    assert!(!phone.identity().unwrap().connected);
    phone.lock().unwrap();
    sender.lock().unwrap();
}
