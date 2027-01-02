use super::*;
use mesh_talk_core::node::SyncCategory;

fn label(phone: &MobileSession, account: &str) -> Option<ContactLabel> {
    phone
        .inbox_page(false, None, Some(account.into()))
        .unwrap()
        .selected?
        .label
}

#[test]
fn a_private_pin_changes_pages_without_creating_a_send_route() {
    let dir = tempfile::tempdir().unwrap();
    let last = "ff".repeat(16);
    let session = create(&dir, "Me");
    for n in 1..=50 {
        session
            .save_draft(format!("{n:032x}"), format!("message {n}"), None)
            .unwrap();
    }
    session
        .save_draft(last.clone(), "on a later page".into(), None)
        .unwrap();
    let first = session.contact_targets(None).unwrap();
    assert_eq!(first.people.len(), 48);
    assert!(
        first
            .people
            .iter()
            .all(|p| !p.has_history && p.draft_preview.is_none())
    );
    let second = session.contact_targets(first.next).unwrap();
    assert_eq!(second.people.len(), 3);
    assert_eq!(second.people.last().unwrap().account_id, last);
    assert!(second.next.is_none());
    assert!(session.contact_targets(Some("bad cursor".into())).is_err());
    // Draft-only contacts are searchable but never become forwarding targets.
    assert_eq!(session.search_targets(None).unwrap().people.len(), 1);
    let before = label(&session, &last).unwrap();
    assert!(!before.pinned && before.alias.is_none());
    assert!(!session.device_overview().unwrap().contacts_enabled);
    assert!(
        !session
            .inbox()
            .unwrap()
            .people
            .iter()
            .any(|p| p.account_id == last)
    );
    let own = session.identity().unwrap().account_id;
    for invalid in [own.clone(), "db".repeat(16), "bad".into()] {
        assert!(
            session
                .edit_contact(invalid, before.clone(), true, "Mine".into())
                .is_err()
        );
    }
    for invalid in ["many\nlines".into(), "🌲".repeat(257)] {
        assert!(
            session
                .edit_contact(last.clone(), before.clone(), true, invalid)
                .is_err()
        );
    }
    session
        .edit_contact(last.clone(), before.clone(), true, "  旅行  ".into())
        .unwrap();
    let list = session.inbox().unwrap();
    assert_eq!(list.people[0].account_id, own);
    assert!(list.people[0].label.is_none());
    let top = &list.people[1];
    assert_eq!(top.account_id, last);
    assert_eq!(top.name, "旅行");
    assert_ne!(top.original_name, top.name);
    let current = top.label.clone().unwrap();
    assert!(current.pinned);
    assert!(
        session
            .send(last.clone(), "no route".into(), None, "ad".repeat(32))
            .is_err()
    );
    assert_eq!(
        session.edit_contact(last.clone(), before, false, "".into()),
        Err(MobileError::Conflict)
    );
    session.lock().unwrap();
    let session =
        MobileSession::open(dir.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap();
    assert_eq!(label(&session, &last), Some(current.clone()));
    session
        .edit_contact(last.clone(), current.clone(), false, " ".into())
        .unwrap();
    let cleared = label(&session, &last).unwrap();
    assert!(cleared.revision > current.revision && !cleared.pinned && cleared.alias.is_none());
    session
        .access(|s, _| {
            let row = s
                .node
                .account_preference(SyncCategory::Contacts, &format!("favorite:{last}"))
                .unwrap();
            assert!(row.value.is_none());
            Ok(())
        })
        .unwrap();
    assert_eq!(session.draft(last).unwrap().text, "on a later page");
    session.lock().unwrap();
}

#[test]
fn skip_malformed_contact_records_and_preserve_independent_visibility() {
    let dir = tempfile::tempdir().unwrap();
    let session = create(&dir, "Me");
    let account = "ea".repeat(16);
    session
        .save_draft(account.clone(), "mine".into(), None)
        .unwrap();
    let key = format!("favorite:{account}");
    let publish = |value: &str| {
        session
            .access(|s, _| {
                s.node
                    .set_account_preference(SyncCategory::Contacts, key.clone(), Some(value.into()))
                    .unwrap();
                Ok(())
            })
            .unwrap()
    };
    publish(r#"{"pinned":"wrong"}"#);
    assert!(label(&session, &account).is_none());
    assert!(
        session
            .edit_contact(
                account.clone(),
                ContactLabel::default(),
                true,
                "other".into()
            )
            .is_err()
    );
    publish(r#"{"pinned":true,"hidden":true,"custom_alias":"Harbor"}"#);
    let saved = label(&session, &account).unwrap();
    assert_eq!(saved.alias.as_deref(), Some("Harbor"));
    session
        .edit_contact(account, saved, false, String::new())
        .unwrap();
    session
        .access(|s, _| {
            let raw = s
                .node
                .account_preference(SyncCategory::Contacts, &key)
                .unwrap()
                .value
                .unwrap();
            let metadata = mesh_talk_app::ContactPreference::from_linked(Some(&raw)).unwrap();
            assert!(metadata.hidden && !metadata.pinned && metadata.custom_alias.is_none());
            Ok(())
        })
        .unwrap();
    session.lock().unwrap();
}
