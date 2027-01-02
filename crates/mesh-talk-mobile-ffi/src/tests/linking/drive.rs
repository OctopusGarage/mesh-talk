use super::{groups::joined_group, personal::observe, *};

fn item(phone: &MobileSession) -> DriveRevision {
    let row = phone
        .drive_page(String::new(), String::new(), 0, false)
        .unwrap()
        .items
        .remove(0);
    DriveRevision {
        id: row.id,
        revision: row.revision,
    }
}

fn upload(phone: &MobileSession, bytes: &[u8]) {
    let tx = phone
        .begin_drive_import(String::new(), "report.txt".into(), Some(bytes.len() as u64))
        .unwrap();
    tx.write_chunk(bytes.to_vec()).unwrap();
    phone.store_drive_upload(tx).unwrap();
}

fn read(
    phone: &MobileSession,
    peer: &DrivePeer,
    file: Option<SharedDriveFile>,
) -> Result<SharedDrivePage> {
    let job = phone.begin_drive_read(peer.clone(), 0, file)?;
    job.wait_for_reply()?;
    phone.finish_drive_read(job)
}

#[test]
fn drive_shares_require_a_live_grant_and_download_only_the_selected_bytes() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let sender = create(&a, "Alice");
    let reader = create(&b, "Bob");
    let alice = sender.identity().unwrap().account_id;
    let bob = reader.identity().unwrap().account_id;
    let bytes = b"shared exact bytes";
    upload(&sender, bytes);
    assert!(!sender.drive_sharing().unwrap());
    assert!(sender.set_drive_sharing(true).is_err());
    visible(&sender);
    visible(&reader);
    observe(&sender, &reader);
    observe(&reader, &sender);
    let source = || {
        reader
            .drive_peers(0)
            .unwrap()
            .peers
            .into_iter()
            .find(|p| p.account == alice)
    };
    wait_for(|| source().is_some());
    let peer = source().unwrap();
    assert!(read(&reader, &peer, None).unwrap().paused);
    sender.set_drive_sharing(true).unwrap();
    assert!(read(&reader, &peer, None).unwrap().files.is_empty());
    let selected = item(&sender);
    let grant = |target, days| sender.grant_drive_access(selected.clone(), target, days);
    assert!(grant("00".repeat(32), 7).is_err());
    assert!(grant("office".into(), 7).is_err());
    assert!(grant(bob.clone(), 4).is_err());
    grant(bob.clone(), 7).unwrap();
    let access = || {
        sender
            .drive_access(item(&sender), 0)
            .unwrap()
            .entries
            .remove(0)
    };
    let old = access();
    assert_eq!(old.target, bob);
    assert!(sender.drive_shares(0).unwrap().items[0].shared);
    let listed = read(&reader, &peer, None).unwrap();
    assert!(!listed.paused && !listed.more);
    assert_eq!(listed.files.len(), 1);
    let file = listed.files[0].clone();
    let mut wrong = file.clone();
    wrong.size += 1;
    assert!(read(&reader, &peer, Some(wrong)).is_err());
    assert!(
        reader
            .drive_page(String::new(), String::new(), 0, false)
            .unwrap()
            .items
            .is_empty()
    );
    grant(bob, 1).unwrap();
    assert!(
        sender
            .revoke_drive_access(item(&sender), Some(old))
            .is_err()
    );
    read(&reader, &peer, Some(file.clone())).unwrap();
    assert!(read(&reader, &peer, Some(file.clone())).is_err());
    sender
        .revoke_drive_access(item(&sender), Some(access()))
        .unwrap();
    assert!(sender.drive_shares(0).unwrap().items.is_empty());
    assert!(read(&reader, &peer, Some(file)).is_err());
    let rx = reader.export_drive_item(item(&reader)).unwrap();
    assert_eq!(rx.read_chunk().unwrap(), bytes);
    drop(rx);
    let old = reader.begin_drive_read(peer.clone(), 0, None).unwrap();
    old.cancel();
    assert!(old.wait_for_reply().is_err());
    assert!(reader.finish_drive_read(old).is_err());
    let done = reader.begin_drive_read(peer, 0, None).unwrap();
    done.wait_for_reply().unwrap();
    assert!(sender.finish_drive_read(done.clone()).is_err());
    reader.disconnect().unwrap();
    assert!(reader.finish_drive_read(done).is_err());
    sender.disconnect().unwrap();
    assert!(!sender.drive_sharing().unwrap());
    sender.lock().unwrap();
    reader.lock().unwrap();
}

#[test]
fn drive_group_sharing_rechecks_membership_and_preserves_independent_grants() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (sender, reader, group) = joined_group(&a, &b);
    upload(&sender, b"from the group");
    let own = sender.identity().unwrap().account_id;
    let peer = reader
        .drive_peers(0)
        .unwrap()
        .peers
        .into_iter()
        .find(|p| p.account == own)
        .unwrap();
    sender.set_drive_sharing(true).unwrap();
    assert!(
        sender
            .grant_drive_access(item(&sender), "a0".repeat(32), 7)
            .is_err()
    );
    sender.grant_drive_access(item(&sender), group, 30).unwrap();
    assert_eq!(read(&reader, &peer, None).unwrap().files.len(), 1);
    sender.grant_drive_access(item(&sender), own, 0).unwrap();
    let grants = sender.drive_access(item(&sender), 0).unwrap();
    assert_eq!(grants.entries.len(), 2);
    sender.set_drive_sharing(false).unwrap();
    assert!(read(&reader, &peer, None).unwrap().paused);
    sender.revoke_drive_access(item(&sender), None).unwrap();
    sender.set_drive_sharing(true).unwrap();
    assert!(read(&reader, &peer, None).unwrap().files.is_empty());
    sender.lock().unwrap();
    reader.lock().unwrap();
}

#[test]
fn linked_drive_devices_require_an_explicit_account_grant_even_for_public_files() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let source = create(&a, "Alice");
    let route = visible(&source);
    let code = source
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&b, &route), &route, &code, true).unwrap();
    let phone = sign_in(&b, "alice", PASSWORD).unwrap();
    visible(&phone);
    observe(&source, &phone);
    observe(&phone, &source);
    let me = source.identity().unwrap();
    let peer = || {
        phone
            .drive_peers(0)
            .unwrap()
            .peers
            .into_iter()
            .find(|p| p.device == me.device_id)
    };
    wait_for(|| peer().is_some());
    let peer = peer().unwrap();
    assert_eq!(peer.account, me.account_id);
    let second = phone.identity().unwrap();
    assert!(
        phone
            .device_overview()
            .unwrap()
            .siblings
            .iter()
            .any(|s| s.device_id == me.device_id)
    );
    assert!(
        source
            .device_overview()
            .unwrap()
            .siblings
            .iter()
            .any(|s| s.device_id == second.device_id)
    );
    assert!(
        source
            .drive_peers(0)
            .unwrap()
            .peers
            .iter()
            .any(|s| s.device == second.device_id)
    );
    assert!(read(&phone, &peer, None).unwrap().paused);
    upload(&source, b"my other device");
    source.set_drive_sharing(true).unwrap();
    source
        .grant_drive_access(item(&source), "public:reachable".into(), 7)
        .unwrap();
    assert!(read(&phone, &peer, None).unwrap().files.is_empty());
    source
        .grant_drive_access(item(&source), me.account_id, 0)
        .unwrap();
    let file = read(&phone, &peer, None).unwrap().files.remove(0);
    // A finished network read still needs the current session to publish.
    let pending = phone
        .begin_drive_read(peer.clone(), 0, Some(file.clone()))
        .unwrap();
    pending.wait_for_reply().unwrap();
    pending.cancel();
    assert!(phone.finish_drive_read(pending).is_err());
    assert!(
        phone
            .drive_page(String::new(), String::new(), 0, false)
            .unwrap()
            .items
            .is_empty()
    );
    read(&phone, &peer, Some(file)).unwrap();
    let rx = phone.export_drive_item(item(&phone)).unwrap();
    assert_eq!(rx.read_chunk().unwrap(), b"my other device");
    drop(rx);
    phone.lock().unwrap();
    source.lock().unwrap();
}
