use super::*;
use std::collections::BTreeSet;

#[test]
fn clear_local_history_rechecks_the_page_and_keeps_other_documents_after_unlock() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let me = phone.identity().unwrap().account_id;
    let note = phone
        .send(me.clone(), "one".into(), None, "91".repeat(32))
        .unwrap();
    phone.favorite_text(me.clone(), note).unwrap();
    let page = || phone.message_window(me.clone(), None).unwrap();
    let viewed = page();
    phone
        .send(me.clone(), "two".into(), None, "92".repeat(32))
        .unwrap();
    phone.save_draft(me.clone(), "unsent".into(), None).unwrap();
    assert_eq!(phone.draft(me.clone()).unwrap().text, "unsent");
    assert_eq!(
        phone.clear_local_history(
            me.clone(),
            viewed.history_revision,
            viewed.messages[0].id.clone()
        ),
        Err(MobileError::Conflict)
    );
    let current = page();
    assert_eq!(current.messages.len(), 2);
    let last = current.messages.last().unwrap().id.clone();
    assert!(
        phone
            .clear_local_history("bad".into(), current.history_revision, last.clone())
            .is_err()
    );
    assert_eq!(
        phone.clear_local_history(me.clone(), current.history_revision, "ee".repeat(32)),
        Err(MobileError::Conflict)
    );
    phone
        .clear_local_history(me.clone(), current.history_revision, last)
        .unwrap();
    assert!(page().messages.is_empty());
    assert!(
        phone
            .find_messages(me.clone(), "one".into())
            .unwrap()
            .ids
            .is_empty()
    );
    phone.lock().unwrap();
    let reopened =
        MobileSession::open(dir.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap();
    assert!(
        reopened
            .message_window(me.clone(), None)
            .unwrap()
            .messages
            .is_empty()
    );
    assert_eq!(reopened.draft(me.clone()).unwrap().text, "unsent");
    assert_eq!(reopened.favorites(String::new(), 0).unwrap().items.len(), 1);
    reopened
        .send(me.clone(), "new".into(), None, "93".repeat(32))
        .unwrap();
    assert_eq!(reopened.message_window(me, None).unwrap().messages.len(), 1);
    reopened.lock().unwrap();
}

#[test]
fn clear_local_history_preserves_unresolved_text_until_it_is_reviewed() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let me = phone.identity().unwrap().account_id;
    phone
        .send(me.clone(), "kept".into(), None, "93".repeat(32))
        .unwrap();
    let viewed = phone.message_window(me.clone(), None).unwrap();
    let request = "94".repeat(32);
    phone
        .access(|s, _| s.prepare_text(&me, "first", None, &request, None))
        .unwrap();
    assert_eq!(
        phone.clear_local_history(
            me.clone(),
            viewed.history_revision,
            viewed.messages[0].id.clone()
        ),
        Err(MobileError::Busy)
    );
    assert_eq!(
        phone.pending_send(me.clone()).unwrap().unwrap().request_id,
        request
    );
    assert_eq!(phone.message_window(me, None).unwrap().messages.len(), 1);
    phone.lock().unwrap();
}

#[test]
fn copy_rechecks_the_entire_window_in_history_order_without_saving_a_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let account = phone.identity().unwrap().account_id;
    let send = |n, text| {
        phone
            .send(account.clone(), text, None, format!("{n:064x}"))
            .unwrap()
    };
    let first = send(1, "First\nline".into());
    let last = send(2, "Last".into());
    let ids = vec![last.clone(), first.clone()];
    let copy = |ids| phone.copy_messages(account.clone(), Some(first.clone()), ids);
    assert_eq!(copy(ids.clone()).unwrap(), ["First\nline", "Last"]);
    assert!(copy(vec![]).is_err());
    assert!(copy(vec![first.clone(); 2]).is_err());
    assert!(copy(vec![last.clone(), "aa".repeat(32)]).is_err());
    assert!(
        phone
            .copy_messages("ab".repeat(16), None, ids.clone())
            .is_err()
    );
    phone.erase_local_text(account.clone(), last).unwrap();
    assert!(copy(ids).is_err());
    assert!(phone.favorites(String::new(), 0).unwrap().items.is_empty());
    let mut large = Vec::new();
    for n in 3..19 {
        large.push(send(n, "語".repeat(2730) + "ab"));
    }
    // Sixteen 8 KiB messages fit only without the separators.
    assert!(
        phone
            .copy_messages(account.clone(), None, large.clone())
            .is_err()
    );
    large.pop();
    assert_eq!(
        phone
            .copy_messages(account.clone(), None, large)
            .unwrap()
            .len(),
        15
    );
    phone.lock().unwrap();
    assert!(copy(vec![first.clone()]).is_err());
}

#[test]
fn erase_is_local_bound_to_exact_history_and_preserves_drafts_and_favorites() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let account = phone.identity().unwrap().account_id;
    let send = |n| {
        phone
            .send(account.clone(), "note".into(), None, format!("{n:064x}"))
            .unwrap()
    };
    let first = send(1);
    let second = send(2);
    phone.favorite_text(account.clone(), first.clone()).unwrap();
    phone
        .save_draft(account.clone(), "unsent".into(), Some(second.clone()))
        .unwrap();
    assert!(
        phone
            .erase_local_text("a1".repeat(16), first.clone())
            .is_err()
    );
    assert!(
        phone
            .erase_local_text(account.clone(), "00".repeat(32))
            .is_err()
    );
    assert_eq!(phone.history(account.clone(), 4).unwrap().len(), 2);
    phone
        .erase_local_text(account.clone(), first.clone())
        .unwrap();
    assert!(
        phone
            .erase_local_text(account.clone(), first.clone())
            .is_err()
    );
    assert!(
        phone
            .message_window(account.clone(), Some(first.clone()))
            .unwrap()
            .missing
    );
    phone.lock().unwrap();
    let phone =
        MobileSession::open(dir.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap();
    assert_eq!(
        phone
            .find_messages(account.clone(), "Note".into())
            .unwrap()
            .ids,
        std::slice::from_ref(&second)
    );
    assert_eq!(
        phone.favorites("Note".into(), 0).unwrap().items[0].messages[0].message_id,
        first
    );
    let draft = phone.draft(account).unwrap();
    assert_eq!(draft.text, "unsent");
    assert_eq!(draft.reply_to.as_ref(), Some(&second));
    phone.lock().unwrap();
}

#[test]
fn windows_cross_the_old_cutoff_in_both_directions_and_jump_by_logical_id() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let account = phone.identity().unwrap().account_id;
    let mut ids = Vec::new();
    for i in 0..201 {
        let id = phone
            .send(
                account.clone(),
                format!("note {i}"),
                None,
                format!("{:064x}", i + 1),
            )
            .unwrap();
        ids.push(id);
    }
    let latest = phone.message_window(account.clone(), None).unwrap();
    assert_eq!(latest.messages.len(), 40);
    assert!(latest.older && !latest.newer && !latest.missing);
    let matches = phone
        .find_messages(account.clone(), " NOte 0 ".into())
        .unwrap();
    assert_eq!(matches.ids, [ids[0].clone()]);
    assert_eq!(matches.coverage, 2000);
    let scope = phone.search_targets(None).unwrap();
    assert_eq!(scope.people.len(), 1);
    assert_eq!(scope.people[0].account_id, account);
    assert!(scope.next.is_none());
    assert!(!matches.truncated);
    assert!(
        phone
            .find_messages("ab".repeat(16), "note".into())
            .unwrap()
            .ids
            .is_empty()
    );
    assert!(phone.find_messages(account.clone(), " ".into()).is_err());
    assert!(
        phone
            .find_messages(account.clone(), "x".repeat(4097))
            .is_err()
    );
    let all = phone.find_messages(account.clone(), "note".into()).unwrap();
    assert_eq!(all.ids.len(), 200);
    assert!(all.truncated);
    assert!(!all.ids.contains(&ids[0]));
    let mut page = latest;
    let mut seen = BTreeSet::new();
    for _ in 0..12 {
        assert!(page.messages.len() <= 49);
        seen.extend(page.messages.iter().map(|m| m.id.clone()));
        if !page.older {
            break;
        }
        let id = page.messages[0].id.clone();
        page = phone
            .message_window(account.clone(), Some(id.clone()))
            .unwrap();
        assert_ne!(page.messages[0].id, id);
        assert!(page.messages.iter().any(|m| m.id == id));
    }
    assert!(!page.older);
    assert_eq!(seen, ids.iter().cloned().collect());
    let first = page.messages[0].id.clone();
    for _ in 0..12 {
        if !page.newer {
            break;
        }
        let id = page.messages.last().unwrap().id.clone();
        page = phone
            .message_window(account.clone(), Some(id.clone()))
            .unwrap();
        assert_ne!(page.messages.last().unwrap().id, id);
    }
    assert!(!page.newer);
    let found = phone
        .message_window(account.clone(), Some(first.clone()))
        .unwrap();
    assert_eq!(found.messages[0].id, first);
    assert!(!found.missing);
    let foreign = phone.message_window("ef".repeat(16), Some(first)).unwrap();
    assert!(foreign.missing && foreign.messages.is_empty());
    assert!(
        phone
            .message_window(account.clone(), Some("invalid".into()))
            .is_err()
    );
    let missing = phone
        .message_window(account, Some("fd".repeat(32)))
        .unwrap();
    assert!(missing.missing && missing.messages.is_empty());
    phone.lock().unwrap();
}

#[test]
fn all_drafts_are_reachable_with_stable_cursors_and_no_contact_authority() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let own = phone.identity().unwrap().account_id;
    let mut expected = BTreeSet::from([own.clone()]);
    for i in 1..=137_usize {
        let id = format!("{i:032x}");
        phone
            .save_draft(id.clone(), format!("draft {i}"), None)
            .unwrap();
        expected.insert(id);
    }
    let mut page = phone.inbox().unwrap();
    assert_eq!(page.people[0].account_id, own);
    let scope = phone.search_targets(None).unwrap();
    assert_eq!(scope.people.len(), 1, "draft text is not message history");
    assert_eq!(scope.people[0].account_id, own);
    assert!(page.previous.is_none());
    let mut seen = BTreeSet::new();
    let mut pages = Vec::new();
    loop {
        assert!(page.people.len() <= 48);
        pages.push(page.people[0].account_id.clone());
        assert_eq!(page.total, 138);
        for contact in &page.people {
            assert!(seen.insert(contact.account_id.clone()));
            assert!(!contact.nearby);
            if contact.account_id != own {
                assert!(contact.has_draft && !contact.has_history);
            }
        }
        let Some(next) = page.next.take() else { break };
        page = phone
            .inbox_page(false, Some(next), Some(own.clone()))
            .unwrap();
        assert_eq!(page.selected.as_ref().unwrap().account_id, own);
    }
    assert_eq!(seen, expected);
    assert!(pages.len() >= 3);
    while let Some(previous) = page.previous.take() {
        pages.pop();
        page = phone.inbox_page(false, Some(previous), None).unwrap();
        assert_eq!(page.people[0].account_id, *pages.last().unwrap());
    }
    assert_eq!(pages.len(), 1);
    assert!(
        phone
            .inbox_page(true, None, None)
            .unwrap()
            .people
            .is_empty()
    );
    assert!(phone.inbox_page(false, Some("bad".into()), None).is_err());
    let draft = format!("{:032x}", 137);
    assert!(
        phone
            .send(draft.clone(), "no proof".into(), None, "a3".repeat(32))
            .is_err()
    );
    assert_eq!(phone.draft(draft).unwrap().text, "draft 137");
    phone.lock().unwrap();
}

#[test]
fn chat_previews_never_reveal_protected_text_or_advance_the_composer_version() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let account = "56".repeat(16);
    phone
        .save_draft(
            account.clone(),
            format!("one\ntwo {}", "好".repeat(120)),
            None,
        )
        .unwrap();
    phone.draft(account.clone()).unwrap();
    let row = || {
        phone
            .inbox()
            .unwrap()
            .people
            .into_iter()
            .find(|p| p.account_id == account)
            .unwrap()
    };
    let preview = row().draft_preview.unwrap();
    assert!(preview.starts_with("one two "));
    assert_eq!(preview.chars().count(), 96);
    phone
        .access(|s, _| {
            use mesh_talk_core::node::{AccountDocumentKey, DocumentConversation};
            let key = AccountDocumentKey::Draft {
                conversation: DocumentConversation::Account(account.clone()),
            };
            let initial = s.node.account_document_meta(&key).unwrap().version();
            s.node
                .put_account_document_if(
                    key,
                    br#"{"text":"protected text","protection":"authenticate"}"#.to_vec(),
                    Some(initial),
                    |commit| commit(),
                )
                .unwrap();
            Ok(())
        })
        .unwrap();
    let protected = row();
    assert!(protected.has_draft);
    assert!(protected.draft_preview.is_none());
    assert!(matches!(
        phone.save_draft(account.clone(), "stale edit".into(), None),
        Err(MobileError::Conflict)
    ));
    let restored = phone.draft(account).unwrap();
    assert_eq!(
        restored.protection,
        Some(crate::chat::Protection::Authenticate)
    );
    assert_eq!(restored.text, "protected text");
    phone.lock().unwrap();
}
