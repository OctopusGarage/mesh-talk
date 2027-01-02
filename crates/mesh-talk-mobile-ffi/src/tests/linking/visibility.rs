use super::{personal::observe, *};
use crate::{ContactChange, ContactReview};

fn review(phone: &MobileSession, id: &str) -> ContactReview {
    let me = phone.identity().unwrap();
    let page = phone.message_window(id.into(), None).unwrap();
    ContactReview {
        owner: me.account_id,
        device: me.device_id,
        account_id: id.into(),
        history_revision: page.history_revision,
        latest_id: page.messages.last().map(|m| m.id.clone()),
    }
}

fn visible_in(phone: &MobileSession, id: &str, nearby: bool) -> bool {
    let page = phone.inbox_page(nearby, None, Some(id.into())).unwrap();
    page.people.iter().any(|p| p.account_id == id)
}

// A sibling can advance the account-wide history revision while a review
// is open. Simulate reopening it only when the exact chat tail is unchanged.
// A conflict without a newer revision is a failure, not a reason to retry.
#[track_caller]
fn confirm_current(phone: &MobileSession, peer: &str, action: fn() -> ContactChange) {
    let mut shown = review(phone, peer);
    wait_for(|| match phone.change_contact(shown.clone(), action()) {
        Ok(()) => true,
        Err(MobileError::Conflict) => {
            let next = review(phone, peer);
            assert_eq!(next.latest_id, shown.latest_id);
            assert_ne!(next.history_revision, shown.history_revision);
            shown = next;
            false
        }
        Err(error) => panic!("unexpected contact change failure: {error:?}"),
    });
}

#[test]
fn contact_visibility_hiding_is_local_and_linked_removal_outlives_discovery() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let c = tempfile::tempdir().unwrap();
    let desktop = create(&a, "Desktop");
    let source = visible(&desktop);
    let code = desktop
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&b, &source), &source, &code, true).unwrap();
    let phone = sign_in(&b, "alice", PASSWORD).unwrap();
    let other = create(&c, "Friend");
    let peer = other.identity().unwrap().account_id;
    let own = phone.identity().unwrap().account_id;
    visible(&phone);
    visible(&other);
    for device in [&phone, &desktop] {
        observe(device, &other);
        observe(&other, device);
    }
    observe(&phone, &desktop);
    observe(&desktop, &phone);
    let incoming = |n: u8| {
        other
            .send(
                own.clone(),
                format!("letter {n}"),
                None,
                format!("{n:02x}").repeat(32),
            )
            .unwrap();
        wait_for(|| {
            phone
                .history(peer.clone(), 4)
                .is_ok_and(|items| items.iter().any(|m| m.text == format!("letter {n}")))
        });
    };
    phone.set_message_alerts(true).unwrap();
    incoming(71);
    wait_for(|| visible_in(&desktop, &peer, false));
    let shown = review(&phone, &peer);
    assert!(
        desktop
            .change_contact(shown.clone(), ContactChange::Hide)
            .is_err()
    );
    assert!(
        phone
            .change_contact(review(&phone, &own), ContactChange::Delete)
            .is_err()
    );
    assert!(visible_in(&phone, &peer, true));
    let directory = phone.contact_targets(None).unwrap();
    assert_eq!(
        directory
            .people
            .iter()
            .filter(|p| p.account_id == peer)
            .count(),
        1
    );
    confirm_current(&phone, &peer, || ContactChange::Hide);
    assert!(!visible_in(&phone, &peer, true));
    assert!(!visible_in(&phone, &peer, false));
    let suppressed = phone.inbox_page(false, None, Some(peer.clone())).unwrap();
    assert!(suppressed.selected_excluded && suppressed.selected.is_none());
    assert!(
        phone
            .contact_targets(None)
            .unwrap()
            .people
            .iter()
            .all(|p| p.account_id != peer)
    );
    assert!(visible_in(&desktop, &peer, false));
    assert!(
        !phone
            .search_targets(None)
            .unwrap()
            .people
            .iter()
            .any(|p| p.account_id == peer)
    );
    assert!(phone.find_messages(peer.clone(), "letter".into()).is_err());
    incoming(72);
    let hidden = phone.inbox().unwrap();
    assert!(hidden.new_alerts.is_empty() && hidden.active_alerts.is_empty());
    assert!(phone.call_targets(peer.clone()).is_err());
    assert!(!visible_in(&phone, &peer, false));
    assert!(visible_in(&desktop, &peer, false));
    let row = phone.managed_contacts(false, 0).unwrap().rows.remove(0);
    assert_eq!(row.account_id, peer);
    assert!(desktop.restore_contact(row.clone()).is_err());
    phone.restore_contact(row.clone()).unwrap();
    assert!(phone.restore_contact(row).is_err());
    assert!(visible_in(&phone, &peer, false));
    assert!(matches!(
        phone.change_contact(shown, ContactChange::DeleteAndClear),
        Err(MobileError::Conflict)
    ));
    assert_eq!(phone.history(peer.clone(), 3).unwrap().len(), 2);
    confirm_current(&phone, &peer, || ContactChange::Delete);
    wait_for(|| !visible_in(&desktop, &peer, false));
    for device in [&phone, &desktop] {
        observe(device, &other);
        assert!(!visible_in(device, &peer, true));
        assert_eq!(device.managed_contacts(true, 0).unwrap().total, 1);
        assert!(
            !device
                .search_targets(None)
                .unwrap()
                .people
                .iter()
                .any(|p| p.account_id == peer)
        );
    }
    let old = phone.managed_contacts(true, 0).unwrap().rows.remove(0);
    incoming(73);
    wait_for(|| visible_in(&phone, &peer, false) && visible_in(&desktop, &peer, false));
    assert!(phone.restore_contact(old).is_err());
    assert_eq!(phone.history(peer.clone(), 4).unwrap().len(), 3);
    wait_for(|| desktop.history(peer.clone(), 4).unwrap().len() == 3);
    confirm_current(&phone, &peer, || ContactChange::DeleteAndClear);
    wait_for(|| {
        !visible_in(&desktop, &peer, false) && desktop.history(peer.clone(), 4).unwrap().is_empty()
    });
    assert!(phone.history(peer.clone(), 4).unwrap().is_empty());
    assert_eq!(other.history(own, 4).unwrap().len(), 3);
    let removed = phone.managed_contacts(true, 0).unwrap().rows.remove(0);
    phone.restore_contact(removed).unwrap();
    observe(&desktop, &other);
    wait_for(|| desktop.managed_contacts(true, 0).unwrap().total == 0);
    assert!(phone.history(peer.clone(), 4).unwrap().is_empty());
    observe(&phone, &other);
    let staged = "85".repeat(32);
    phone.draft(peer.clone()).unwrap();
    phone
        .access(|s, _| s.prepare_text(&peer, "pending", None, &staged, None))
        .unwrap();
    for action in [ContactChange::Hide, ContactChange::DeleteAndClear] {
        assert!(matches!(
            phone.change_contact(review(&phone, &peer), action),
            Err(MobileError::Busy)
        ));
    }
    assert_eq!(
        phone.pending_send(peer).unwrap().unwrap().request_id,
        staged
    );
}

#[test]
fn contact_visibility_preserves_drafts_through_lock_and_rejects_broken_policy() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let mut ids = Vec::new();
    for n in 1..=13 {
        let id = format!("{n:032x}");
        phone
            .save_draft(id.clone(), "remember".into(), None)
            .unwrap();
        phone
            .change_contact(review(&phone, &id), ContactChange::Hide)
            .unwrap();
        ids.push(id);
    }
    let owner = phone.identity().unwrap();
    let path = phone
        .access(|s, _| {
            Ok(s.profile.directory.join(format!(
                "hidden-{}-{}.log",
                owner.account_id, owner.device_id
            )))
        })
        .unwrap();
    assert!(
        !std::fs::read(&path)
            .unwrap()
            .windows(32)
            .any(|w| w == ids[0].as_bytes())
    );
    phone.lock().unwrap();
    let reopened = MobileSession::open(root(&dir), PASSWORD.into(), None).unwrap();
    assert_eq!(reopened.inbox().unwrap().total, 1);
    let first = reopened.managed_contacts(false, 0).unwrap();
    assert_eq!((first.total, first.rows.len()), (13, 12));
    let mut last = reopened.managed_contacts(false, 12).unwrap();
    assert_eq!(last.rows.len(), 1);
    let row = last.rows.pop().unwrap();
    assert_eq!(row.account_id, ids[12]);
    reopened.restore_contact(row).unwrap();
    assert_eq!(reopened.inbox().unwrap().total, 2);
    assert_eq!(reopened.draft(ids[12].clone()).unwrap().text, "remember");
    reopened.lock().unwrap();
    std::fs::write(&path, b"broken").unwrap();
    let locked = MobileSession::open(root(&dir), PASSWORD.into(), None).unwrap();
    assert!(locked.inbox().is_err());
    assert!(locked.search_targets(None).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"broken");
}
