mod adopting;
mod drive;
mod groups;
mod permissions;
mod personal;
mod sharing;
mod temporary;
mod visibility;
mod voice;

#[test]
fn a_new_sibling_never_inherits_another_contact_device_verification() {
    let one = tempfile::tempdir().unwrap();
    let two = tempfile::tempdir().unwrap();
    let receiver = tempfile::tempdir().unwrap();
    let desktop = create(&one, "Desktop");
    let source = visible(&desktop);
    let code = desktop
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&two, &source), &source, &code, true).unwrap();
    let phone = sign_in(&two, "alice", PASSWORD).unwrap();
    let account = desktop.identity().unwrap().account_id;
    let first = desktop.identity().unwrap().device_id;
    let second = phone.identity().unwrap().device_id;
    let bob = create(&receiver, "Bob");
    visible(&phone);
    visible(&bob);
    personal::observe(&bob, &desktop);
    bob.change_verification(account.clone(), None, Some(first.clone()))
        .unwrap();
    personal::observe(&bob, &phone);
    let both = bob.contact_verification(account.clone()).unwrap();
    assert_eq!(both.verified.as_deref(), Some(first.as_str()));
    assert!(both.devices.contains(&second));
    assert!(
        bob.change_verification(account.clone(), None, Some(second.clone()))
            .is_err()
    );
    bob.change_verification(account.clone(), both.verified, Some(second.clone()))
        .unwrap();
    assert!(
        bob.change_verification(account.clone(), Some(first), None)
            .is_err()
    );
    bob.lock().unwrap();
    desktop.lock().unwrap();
    phone.lock().unwrap();
    let offline = MobileSession::open(root(&receiver), PASSWORD.into(), None).unwrap();
    let saved = offline.contact_verification(account).unwrap();
    assert_eq!(saved.verified, Some(second));
    assert!(saved.devices.is_empty());
    offline.lock().unwrap();
}

use super::*;
use mesh_talk_core::node::EnrollmentSource;
use std::net::Ipv4Addr;
use tempfile::TempDir;

fn root(dir: &TempDir) -> String {
    dir.path().to_str().unwrap().to_owned()
}

fn sign_in(dir: &TempDir, name: &str, password: &str) -> Result<Arc<MobileSession>> {
    MobileSession::sign_in(root(dir), name.into(), password.into(), None)
}

fn visible(phone: &MobileSession) -> EnrollmentSource {
    phone
        .access(|s, runtime| {
            s.node.initialize_physical_lan_only(false);
            s.connect(runtime, 0)?;
            let announcement = s
                .node
                .signed_announce(&s.name, s.lan.as_ref().unwrap().listen_tcp_port());
            Ok(EnrollmentSource::from_announce(announcement, Ipv4Addr::LOCALHOST.into()).unwrap())
        })
        .unwrap()
}

fn attempt(dir: &TempDir, source: &EnrollmentSource) -> Arc<MobileEnrollment> {
    let attempt = MobileEnrollment::begin(root(dir)).unwrap();
    attempt.set_sources(vec![source.clone()]).unwrap();
    attempt
}

fn join(
    attempt: &MobileEnrollment,
    source: &EnrollmentSource,
    code: &str,
    history: bool,
) -> Result<String> {
    attempt.join(
        source.account_id(),
        source.public_identity().user_id(),
        code.into(),
        history,
    )
}

#[test]
fn native_link_preserves_the_account_but_never_copies_device_keys_or_unlocks_the_phone() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let third = tempfile::tempdir().unwrap();
    let owner = create(&first, "Same nickname");
    let original = owner.identity().unwrap();
    owner
        .send(
            original.account_id.clone(),
            "Not requested".into(),
            None,
            "35".repeat(32),
        )
        .unwrap();
    let peer = "82".repeat(16);
    owner
        .save_draft(peer.clone(), "Before upgrade".into(), None)
        .unwrap();
    assert!(
        owner
            .start_linking("owner".into(), PASSWORD.into())
            .is_err()
    );
    let source = visible(&owner);
    assert!(
        owner
            .start_linking("owner".into(), "wrong password".into())
            .is_err()
    );
    assert!(!first.path().join("profile/login").exists());
    let code = owner
        .start_linking("owner".into(), PASSWORD.into())
        .unwrap();
    let target = attempt(&second, &source);
    assert!(
        target
            .join(source.account_id(), "00".repeat(16), code.clone(), false)
            .is_err()
    );
    assert!(join(&target, &source, &"0".repeat(32), false).is_err());
    assert!(!second.path().join("profile").exists());
    assert_eq!(join(&target, &source, &code, false).unwrap(), "owner");
    assert!(MobileEnrollment::begin(root(&second)).is_err());
    assert!(join(&attempt(&third, &source), &source, &code, true).is_err());
    assert_eq!(owner.device_overview().unwrap().siblings.len(), 1);
    owner.lock().unwrap();
    for dir in [&first, &second] {
        assert!(MobileSession::open(root(dir), PASSWORD.into(), None).is_err());
        assert!(sign_in(dir, "wrong", PASSWORD).is_err());
        assert!(sign_in(dir, "owner", "wrong password").is_err());
    }
    let linked = sign_in(&second, "owner", PASSWORD).unwrap();
    let identity = linked.identity().unwrap();
    assert_eq!(identity.account_id, original.account_id);
    assert_eq!(identity.display_name, original.display_name);
    assert_ne!(identity.device_id, original.device_id);
    assert!(!identity.connected);
    assert_eq!(linked.device_overview().unwrap().siblings.len(), 1);
    linked
        .access(|s, _| {
            assert!(!s.node.device_sync_policy().history);
            Ok(())
        })
        .unwrap();
    assert!(
        linked
            .history(original.account_id.clone(), 10)
            .unwrap()
            .is_empty()
    );
    let overview = linked.device_overview().unwrap();
    assert!(!overview.history_enabled);
    assert_eq!(overview.siblings[0].history, SyncProgress::Disabled);
    assert_eq!(overview.siblings[0].device_id, original.device_id);
    linked.set_history_sync(true).unwrap();
    assert!(linked.device_overview().unwrap().history_enabled);
    let note_id = linked
        .send(
            original.account_id.clone(),
            "Requested history".into(),
            None,
            "36".repeat(32),
        )
        .unwrap();
    let source = visible(&linked);
    let code = linked
        .start_linking("owner".into(), PASSWORD.into())
        .unwrap();
    let target = attempt(&third, &source);
    assert_eq!(join(&target, &source, &code, true).unwrap(), "owner");
    linked.disconnect().unwrap();
    assert_eq!(identity, linked.identity().unwrap());
    linked.lock().unwrap();
    let next = sign_in(&third, "owner", PASSWORD).unwrap();
    next.access(|s, _| {
        assert!(s.node.device_sync_policy().history);
        Ok(())
    })
    .unwrap();
    assert_eq!(next.identity().unwrap().account_id, original.account_id);
    let notes = next.history(original.account_id.clone(), 10).unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, note_id);
    assert_eq!(notes[0].text, "Requested history");
    let migrated = sign_in(&first, "owner", PASSWORD).unwrap();
    assert_eq!(migrated.identity().unwrap().device_id, original.device_id);
    assert_eq!(migrated.draft(peer).unwrap().text, "Before upgrade");
    migrated.lock().unwrap();
    // Losing the entire login directory must not make an enrolled profile legacy.
    std::fs::remove_dir_all(first.path().join("profile/login")).unwrap();
    assert!(MobileSession::open(root(&first), PASSWORD.into(), None).is_err());
}

#[test]
fn all_sync_requires_credentials_and_respects_a_joiners_history_choice() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = MobileSession::register(
        root(&first),
        "alice".into(),
        PASSWORD.into(),
        "Alice".into(),
    )
    .unwrap();
    let source = visible(&owner);
    let issue =
        |password: &str| owner.start_linking_with_sync("alice".into(), password.into(), true);
    assert!(issue("incorrect password").is_err());
    assert!(!owner.device_overview().unwrap().attachments_enabled);
    let code = issue(PASSWORD).unwrap();
    let all = owner.device_overview().unwrap();
    assert!(
        all.history_enabled
            && all.attachments_enabled
            && all.profile_enabled
            && all.appearance_enabled
            && all.contacts_enabled
    );
    assert_eq!(
        owner.set_sync_category(SyncOption::Profile, false),
        Err(MobileError::Busy)
    );
    assert_eq!(
        join(&attempt(&second, &source), &source, &code, false).unwrap(),
        "alice"
    );
    owner.lock().unwrap();
    let linked = sign_in(&second, "alice", PASSWORD).unwrap();
    let settings = linked.device_overview().unwrap();
    assert!(!settings.history_enabled);
    assert!(
        settings.attachments_enabled
            && settings.profile_enabled
            && settings.appearance_enabled
            && settings.contacts_enabled
    );
    assert_eq!(settings.siblings.len(), 1);
    assert!(!settings.siblings[0].online);
    linked
        .set_sync_category(SyncOption::Contacts, false)
        .unwrap();
    linked.lock().unwrap();
    let settings = sign_in(&second, "alice", PASSWORD)
        .unwrap()
        .device_overview()
        .unwrap();
    assert!(
        !settings.contacts_enabled && !settings.history_enabled && settings.attachments_enabled
    );
}

#[test]
fn cancel_and_competing_creation_cannot_replace_a_local_profile() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = MobileSession::register(
        root(&first),
        "owner".into(),
        PASSWORD.into(),
        "Original".into(),
    )
    .unwrap();
    let source = visible(&owner);
    let code = owner
        .start_linking("owner".into(), PASSWORD.into())
        .unwrap();
    let canceled = attempt(&second, &source);
    canceled.cancel();
    assert!(join(&canceled, &source, &code, false).is_err());
    owner.stop_linking().unwrap();
    let target = attempt(&second, &source);
    assert!(join(&target, &source, &code, false).is_err());
    assert!(!second.path().join("profile").exists());
    let code = owner
        .start_linking("owner".into(), PASSWORD.into())
        .unwrap();
    let other = create(&second, "Unrelated");
    let id = other.identity().unwrap();
    other.lock().unwrap();
    assert!(join(&target, &source, &code, true).is_err());
    assert_eq!(
        MobileSession::open(root(&second), PASSWORD.into(), None)
            .unwrap()
            .identity()
            .unwrap(),
        id
    );
}

#[test]
fn adding_a_linked_user_preserves_an_old_profile_and_refuses_duplicate_accounts() {
    let source_dir = tempfile::tempdir().unwrap();
    let phone_dir = tempfile::tempdir().unwrap();
    let source_user = MobileSession::register(
        root(&source_dir),
        "linked".into(),
        PASSWORD.into(),
        "Source".into(),
    )
    .unwrap();
    let source = visible(&source_user);
    let source_id = source_user.identity().unwrap();
    let original = create(&phone_dir, "Original");
    let original_id = original.identity().unwrap();
    original.lock().unwrap();
    let build_attempt = || {
        let next = MobileEnrollment::begin_additional(root(&phone_dir)).unwrap();
        next.set_sources(vec![source.clone()]).unwrap();
        next
    };
    let canceled = build_attempt();
    canceled.cancel();
    let code = source_user
        .start_linking("linked".into(), PASSWORD.into())
        .unwrap();
    assert!(join(&canceled, &source, &code, false).is_err());
    assert!(source_user.device_overview().unwrap().invitation_active);
    assert!(!local_profiles(root(&phone_dir)).unwrap().named);
    let pending = build_attempt();
    let active = MobileSession::open(root(&phone_dir), PASSWORD.into(), None).unwrap();
    assert!(matches!(
        join(&pending, &source, &code, false),
        Err(MobileError::Busy)
    ));
    assert!(source_user.device_overview().unwrap().invitation_active);
    active.lock().unwrap();
    assert_eq!(join(&pending, &source, &code, false).unwrap(), "linked");
    let options = local_profiles(root(&phone_dir)).unwrap();
    assert!(options.named && options.legacy);
    let linked = sign_in(&phone_dir, "linked", PASSWORD).unwrap();
    assert_eq!(linked.identity().unwrap().account_id, source_id.account_id);
    assert_ne!(linked.identity().unwrap().device_id, source_id.device_id);
    linked.lock().unwrap();
    let code = source_user
        .start_linking("linked".into(), PASSWORD.into())
        .unwrap();
    assert!(matches!(
        join(&build_attempt(), &source, &code, true),
        Err(MobileError::AccountExists)
    ));
    assert!(source_user.device_overview().unwrap().invitation_active);
    source_user.lock().unwrap();
    let original = MobileSession::open(root(&phone_dir), PASSWORD.into(), None).unwrap();
    assert_eq!(original.identity().unwrap(), original_id);
    let _nearby = visible(&original);
    assert!(matches!(
        original.start_linking("linked".into(), PASSWORD.into()),
        Err(MobileError::AccountExists)
    ));
    assert!(!phone_dir.path().join("profile/login").exists());
    original
        .start_linking("first".into(), PASSWORD.into())
        .unwrap();
    assert!(original.device_overview().unwrap().invitation_active);
    original.lock().unwrap();
    let options = local_profiles(root(&phone_dir)).unwrap();
    assert!(options.named && !options.legacy);
    let first = sign_in(&phone_dir, "first", PASSWORD).unwrap();
    assert_eq!(first.identity().unwrap().device_id, original_id.device_id);
    assert!(!first.device_overview().unwrap().invitation_active);
    first.lock().unwrap();
    assert_eq!(
        sign_in(&phone_dir, "linked", PASSWORD)
            .unwrap()
            .identity()
            .unwrap()
            .account_id,
        source_id.account_id
    );
}

#[test]
fn a_linked_login_name_collision_preserves_the_existing_local_user() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let source_user =
        MobileSession::register(root(&first), "shared".into(), PASSWORD.into(), "New".into())
            .unwrap();
    let source = visible(&source_user);
    let phone = MobileSession::register(
        root(&second),
        "shared".into(),
        "local password".into(),
        "Old".into(),
    )
    .unwrap();
    let local = phone.identity().unwrap();
    phone.lock().unwrap();
    let attempt = MobileEnrollment::begin_additional(root(&second)).unwrap();
    attempt.set_sources(vec![source.clone()]).unwrap();
    let code = source_user
        .start_linking("shared".into(), PASSWORD.into())
        .unwrap();
    assert!(matches!(
        join(&attempt, &source, &code, false),
        Err(MobileError::AccountExists)
    ));
    assert!(!second.path().join("profiles").exists());
    assert!(sign_in(&second, "shared", PASSWORD).is_err());
    let reopened = sign_in(&second, "shared", "local password").unwrap();
    assert_eq!(reopened.identity().unwrap(), local);
    reopened.lock().unwrap();
    source_user.lock().unwrap();
}

#[test]
fn signed_login_changes_and_second_factor_survive_restarts_and_enrollment() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = MobileSession::register(
        root(&first),
        "original".into(),
        PASSWORD.into(),
        "Alice".into(),
    )
    .unwrap();
    let id = owner.identity().unwrap().account_id;
    let rotated = "  a different password  ";
    owner
        .access(|s, _| {
            // A private access update in the desktop wire format. The fixed
            // recovery verifier is for the test string "test-recovery".
            let hash =
                hex::decode("44bfd38b03e12217ea81aa70c83d6fcc9eb5e75808740dc2d42bbd3ff86e4d0e")
                    .unwrap();
            let record = serde_json::json!({
                "version": 1, "login_name": "updated", "password": rotated, "sync_all": true,
                "security": {"version": 1, "generation": 1, "totp": {
                    "secret": vec![42u8; 20], "recovery_hashes": [hash]
                }}
            });
            s.node
                .publish_account_access_if(serde_json::to_vec(&record).unwrap(), |commit| commit())
                .unwrap();
            Ok(())
        })
        .unwrap();
    owner.inbox().unwrap();
    assert_eq!(
        owner.identity().unwrap().login_name.as_deref(),
        Some("updated")
    );
    let source = visible(&owner);
    assert!(
        owner
            .start_linking("original".into(), PASSWORD.into())
            .is_err()
    );
    let code = owner
        .start_linking("updated".into(), rotated.into())
        .unwrap();
    join(&attempt(&second, &source), &source, &code, false).unwrap();
    owner.lock().unwrap();
    for dir in [&first, &second] {
        assert!(sign_in(dir, "original", PASSWORD).is_err());
        assert!(sign_in(dir, "updated", rotated.trim()).is_err());
        assert!(matches!(
            sign_in(dir, "updated", rotated),
            Err(MobileError::SecondFactor)
        ));
        let verify = |code: &str| {
            MobileSession::sign_in(
                root(dir),
                "updated".into(),
                rotated.into(),
                Some(code.into()),
            )
        };
        assert!(verify("invalid").is_err());
        let phone = verify("test-recovery").unwrap();
        assert_eq!(phone.identity().unwrap().account_id, id);
        if dir.path() == second.path() {
            phone
                .access(|s, _| {
                    assert!(!s.node.device_sync_policy().history);
                    Ok(())
                })
                .unwrap();
        }
        phone.lock().unwrap();
        assert!(verify("test-recovery").is_err());
    }
}

#[test]
fn message_yourself_is_offline_and_does_not_duplicate_sibling_presence() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Notes");
    let account = phone.identity().unwrap().account_id;
    let inbox = phone.inbox().unwrap();
    let notes = inbox
        .people
        .iter()
        .filter(|row| row.account_id == account)
        .collect::<Vec<_>>();
    assert_eq!(notes.len(), 1);
    assert!(!notes[0].nearby);
    let id = phone
        .send(
            account.clone(),
            "From my phone".into(),
            None,
            "12".repeat(32),
        )
        .unwrap();
    let rows = phone.history(account.clone(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert!(rows[0].mine);
    phone.lock().unwrap();
    let reopened = MobileSession::open(root(&dir), PASSWORD.into(), None).unwrap();
    assert_eq!(
        reopened.history(account, 10).unwrap()[0].text,
        "From my phone"
    );
}

#[test]
fn stale_composer_cannot_overwrite_a_new_account_draft() {
    use mesh_talk_core::node::{AccountDocumentKey, DocumentConversation};
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let peer = "42".repeat(16);
    phone
        .save_draft(peer.clone(), "Original".into(), None)
        .unwrap();
    assert_eq!(phone.draft(peer.clone()).unwrap().text, "Original");
    phone
        .access(|s, _| {
            let key = AccountDocumentKey::Draft {
                conversation: DocumentConversation::Account(peer.clone()),
            };
            let version = s.node.account_document_meta(&key).map(|m| m.version());
            s.node
                .put_account_document_if(
                    key,
                    br#"{"text":"Edited elsewhere"}"#.to_vec(),
                    version,
                    |commit| commit(),
                )
                .unwrap();
            Ok(())
        })
        .unwrap();
    assert_eq!(
        phone.save_draft(peer.clone(), "Original".into(), None),
        Err(MobileError::Conflict)
    );
    assert_eq!(phone.draft(peer).unwrap().text, "Edited elsewhere");
}

#[test]
fn linked_participant_pulls_new_sign_in_even_when_history_is_off() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = create(&first, "Alice");
    let source = visible(&owner);
    let code = owner
        .start_linking("alice".into(), PASSWORD.into())
        .unwrap();
    join(&attempt(&second, &source), &source, &code, false).unwrap();
    let phone = sign_in(&second, "alice", PASSWORD).unwrap();
    let rotated = "private replacement";
    let announce = owner
        .access(|s, _| {
            let record =
                serde_json::json!({"version":1,"login_name":"new_alias","password":rotated});
            s.node
                .publish_account_access_if(serde_json::to_vec(&record).unwrap(), |commit| commit())
                .unwrap();
            Ok(s.node
                .signed_announce(&s.name, s.lan.as_ref().unwrap().listen_tcp_port()))
        })
        .unwrap();
    phone
        .access(|s, runtime| {
            s.node.initialize_physical_lan_only(false);
            s.connect(runtime, 0)?;
            let mut changes = s.node.subscribe_account_access();
            s.roster.lock().unwrap().update(
                &announce,
                Ipv4Addr::LOCALHOST.into(),
                &s.node.user_id(),
            );
            runtime.block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(12), changes.changed())
                    .await
                    .expect("native participants must pull new account access without history sync")
                    .unwrap();
            });
            Ok(())
        })
        .unwrap();
    phone.inbox().unwrap();
    assert_eq!(
        phone.identity().unwrap().login_name.as_deref(),
        Some("new_alias")
    );
    assert!(!phone.device_overview().unwrap().history_enabled);
    let status = phone.device_overview().unwrap();
    assert!(status.siblings[0].online);
    assert!(status.siblings[0].last_seen_seconds.is_some());
    phone.disconnect().unwrap();
    let offline = phone.device_overview().unwrap();
    assert!(!offline.siblings[0].online);
    assert_eq!(
        offline.siblings[0].last_seen_seconds,
        status.siblings[0].last_seen_seconds
    );
    phone.lock().unwrap();
    owner.lock().unwrap();
    assert!(sign_in(&second, "alice", PASSWORD).is_err());
    assert!(
        !sign_in(&second, "new_alias", rotated)
            .unwrap()
            .identity()
            .unwrap()
            .connected
    );
}

#[test]
fn linked_stickers_follow_appearance_independently_of_chat_history() {
    use super::attachments::{SUN_STICKER, sticker_png};
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let desktop = create(&a, "Desktop");
    let source = visible(&desktop);
    let code = desktop
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&b, &source), &source, &code, false).unwrap();
    let phone = sign_in(&b, "alice", PASSWORD).unwrap();
    // File cards transfer independently when attachment sync is on, even
    // without history. Isolate the appearance document from both paths.
    phone
        .set_sync_category(SyncOption::Attachments, false)
        .unwrap();
    let account = desktop.identity().unwrap().account_id;
    desktop
        .send(
            account.clone(),
            "Private note".into(),
            None,
            "ec".repeat(32),
        )
        .unwrap();
    let stream = desktop
        .begin_file(account.clone(), SUN_STICKER.into(), true)
        .unwrap();
    stream.write_chunk(sticker_png()).unwrap();
    desktop.submit_file(stream).unwrap();
    let message = desktop.history(account.clone(), 1).unwrap().remove(0);
    let saved = desktop
        .save_chat_sticker(account.clone(), message.id)
        .unwrap();
    let pack = super::sticker_packs::checked(&desktop, super::sticker_packs::market("cats"));
    desktop.install_sticker_pack(pack).unwrap();
    let await_document = |client: &MobileSession, present: bool| {
        client
            .access(|s, runtime| {
                let mut changes = s.node.subscribe_account_documents();
                let key = mesh_talk_core::node::AccountDocumentKey::CustomizationPack {
                    pack_id: format!(".sticker-v1-{}", saved.hash),
                };
                let archive = mesh_talk_core::node::AccountDocumentKey::CustomizationPack {
                    pack_id: "cats".into(),
                };
                runtime.block_on(async {
                    tokio::time::timeout(std::time::Duration::from_secs(30), async {
                        loop {
                            if [&key, &archive].into_iter().all(|k| {
                                s.node
                                    .account_document_meta(k)
                                    .is_some_and(|m| m.tombstone != present)
                            }) {
                                break;
                            }
                            changes.changed().await.unwrap();
                        }
                    })
                    .await
                    .expect("linked devices reconcile the exact sticker document");
                });
                Ok(())
            })
            .unwrap();
    };
    assert!(!phone.device_overview().unwrap().history_enabled);
    assert!(!phone.device_overview().unwrap().attachments_enabled);
    assert!(phone.saved_stickers(0).unwrap().sync_enabled);
    visible(&phone);
    personal::observe(&phone, &desktop);
    personal::observe(&desktop, &phone);
    await_document(&phone, true);
    let item = phone.saved_stickers(0).unwrap().items.remove(0);
    assert_eq!(item, saved);
    assert_eq!(
        phone.saved_sticker(item.clone()).unwrap().bytes,
        sticker_png()
    );
    assert!(phone.history(account.clone(), 10).unwrap().is_empty());
    let pack = phone.open_sticker_pack("cats".into()).unwrap();
    assert_eq!(
        phone
            .pack_sticker(pack.clone(), 0)
            .unwrap()
            .card
            .label
            .as_deref(),
        Some("Cool cat")
    );
    phone.remove_sticker_pack(pack).unwrap();
    phone.remove_sticker(item).unwrap();
    await_document(&desktop, false);
    assert!(desktop.sticker_pack_ids().unwrap().is_empty());
    assert!(phone.history(account, 10).unwrap().is_empty());
    assert!(desktop.saved_stickers(0).unwrap().items.is_empty());
    phone.lock().unwrap();
    desktop.lock().unwrap();
}
