use super::{groups::joined_group, personal::observe, *};
use crate::{GroupAction, GroupRole, OperationState};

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

fn conference_policy() -> crate::OfficePolicy {
    crate::OfficePolicy {
        enabled: true,
        send: true,
        receive: true,
        introductions: true,
        call_signals: true,
        ..Default::default()
    }
}

#[test]
fn distributed_voice_uses_one_encrypted_publication_and_retires_on_removal_or_lock() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, peer, group) = joined_group(&a, &b);
    let leader = owner.identity().unwrap().device_id;
    let guest = peer.identity().unwrap();
    let members = vec![leader.clone(), guest.device_id.clone()];
    wait_for(|| {
        owner
            .voice_member(group.clone(), guest.device_id.clone())
            .is_ok_and(|account| account.as_ref() == Some(&guest.account_id))
    });
    let meeting = "eight-device-test".to_string();
    let open = |session: &MobileSession| {
        session
            .begin_conference(group.clone(), meeting.clone())
            .unwrap()
    };
    for session in [&owner, &peer] {
        session.set_routed_discovery(false).unwrap();
        assert!(
            session
                .begin_conference(group.clone(), meeting.clone())
                .is_err()
        );
        session.set_routed_discovery(true).unwrap();
        assert!(
            session
                .begin_conference(group.clone(), meeting.clone())
                .is_err()
        );
        session.set_office_policy(conference_policy()).unwrap();
    }
    let speaker = open(&owner);
    let listener = open(&peer);
    assert!(
        speaker
            .set_roster(vec![leader.clone(), leader.clone()])
            .is_err()
    );
    assert!(listener.set_roster(vec![leader.clone()]).is_err());
    assert!(
        speaker
            .set_roster(vec![leader.clone(), "4".repeat(32)])
            .is_err()
    );
    speaker.set_roster(members.clone()).unwrap();
    listener.set_roster(members.clone()).unwrap();
    assert!(speaker.capture(vec![0; 319]).is_err());
    let pcm = |x: i16| x.to_le_bytes().repeat(160);
    let check_audio = |bytes: &[u8], expected: i16| {
        assert_eq!(bytes.len(), 320);
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .all(|s| i16::from_le_bytes(*s).abs_diff(expected) < 80)
    };
    let mut from_guest = false;
    let mut from_host = false;
    wait_for(|| {
        for session in [&owner, &peer] {
            let inbox = session.inbox().unwrap();
            assert!(inbox.call_signals.is_empty() && inbox.voice_signals.is_empty());
        }
        speaker.capture(pcm(1350)).unwrap();
        listener.capture(pcm(-772)).unwrap();
        from_guest |= check_audio(&speaker.playback().unwrap(), -772);
        from_host |= check_audio(&listener.playback().unwrap(), 1350);
        from_guest && from_host
    });
    assert_eq!(speaker.audible().unwrap(), vec![guest.device_id.clone()]);
    let revoked = speaker.revise_roster().unwrap();
    assert!(speaker.audible().unwrap().is_empty());
    assert_eq!(speaker.playback().unwrap(), pcm(0));
    let latest = speaker.revise_roster().unwrap();
    assert!(!speaker.activate_roster(revoked, members.clone()).unwrap());
    assert!(
        speaker
            .activate_roster(latest, vec![leader.clone()])
            .unwrap()
    );
    assert!(!speaker.activate_roster(latest, members.clone()).unwrap());
    assert!(speaker.audible().unwrap().is_empty());
    assert_eq!(speaker.playback().unwrap(), pcm(0));
    speaker.set_roster(members.clone()).unwrap();
    owner
        .group_action(
            group.clone(),
            owner.group_operation_id().unwrap(),
            GroupAction::Remove,
            Some(guest.account_id),
        )
        .unwrap();
    wait_for(|| {
        owner
            .voice_member(group.clone(), guest.device_id.clone())
            .is_ok_and(|v| v.is_none())
    });
    assert!(speaker.set_roster(members).is_err());
    owner.lock().unwrap();
    peer.disconnect().unwrap();
    for audio in [&speaker, &listener] {
        assert!(audio.capture(pcm(1)).is_err());
        assert!(audio.playback().is_err());
        assert!(audio.audible().is_err());
        audio.stop();
    }
    peer.lock().unwrap();
}

#[test]
#[ignore = "eight independent profiles, 56 live UDP subscriptions"]
fn eight_device_conference_delivers_all_seven_other_tracks_to_each_listener() {
    let dirs = (0..8)
        .map(|_| tempfile::tempdir().unwrap())
        .collect::<Vec<_>>();
    let phones = dirs
        .iter()
        .enumerate()
        .map(|(i, dir)| {
            let phone = create(dir, &format!("Participant {i}"));
            visible(&phone);
            phone.set_office_policy(conference_policy()).unwrap();
            phone
        })
        .collect::<Vec<_>>();
    // Serialize membership through the owner before connecting the full
    // mesh. An accepted local action alone is not a remote membership proof.
    for phone in &phones[1..] {
        observe(&phones[0], phone);
        observe(phone, &phones[0]);
    }
    let accounts = phones
        .iter()
        .skip(1)
        .map(|p| p.identity().unwrap().account_id)
        .collect();
    let group = phones[0]
        .begin_group("Eight peers".into(), accounts)
        .unwrap()
        .finish()
        .unwrap();
    for phone in &phones[1..] {
        wait_for(|| {
            phone
                .group_info(group.clone())
                .is_ok_and(|g| g.role == GroupRole::Invited)
        });
        let id = phone.identity().unwrap().device_id;
        let receipt = phone
            .group_action(
                group.clone(),
                phone.group_operation_id().unwrap(),
                GroupAction::Accept,
                None,
            )
            .unwrap();
        wait_for(|| {
            let status = phone
                .group_operation(group.clone(), receipt.id.clone())
                .unwrap();
            assert!(!matches!(status.state, OperationState::Rejected));
            status.state == OperationState::Committed
                && phones[0]
                    .voice_member(group.clone(), id.clone())
                    .is_ok_and(|account| account.is_some())
        });
    }
    for phone in &phones {
        for peer in &phones {
            if !Arc::ptr_eq(phone, peer) {
                observe(phone, peer);
            }
        }
    }
    let devices = phones
        .iter()
        .map(|p| p.identity().unwrap().device_id)
        .collect::<Vec<_>>();
    for phone in &phones {
        wait_for(|| {
            devices.iter().all(|d| {
                phone
                    .voice_member(group.clone(), d.clone())
                    .is_ok_and(|a| a.is_some())
            })
        });
    }
    let rooms = phones
        .iter()
        .map(|p| {
            let room = p
                .begin_conference(group.clone(), "capacity".into())
                .unwrap();
            room.set_roster(devices.clone()).unwrap();
            room
        })
        .collect::<Vec<_>>();
    let mut heard = [false; 8];
    // Every source contributes 1052 after PCMU decoding. Require all seven
    // distinct signed publishers and a complete mixed frame at every peer.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(45);
    while !heard.iter().all(|v| *v) {
        for phone in &phones {
            let inbox = phone.inbox().unwrap();
            assert!(inbox.call_signals.is_empty() && inbox.voice_signals.is_empty());
        }
        for (i, room) in rooms.iter().enumerate() {
            room.capture(1052i16.to_le_bytes().repeat(160)).unwrap();
            let incoming = room.audible().unwrap();
            let samples = room.playback().unwrap();
            heard[i] |= incoming.len() == 7
                && !incoming.contains(&devices[i])
                && samples == (7 * 1052i16).to_le_bytes().repeat(160);
        }
        assert!(
            std::time::Instant::now() < until,
            "complete mixes {heard:?}, live counts {:?}",
            rooms
                .iter()
                .map(|r| r.audible().unwrap().len())
                .collect::<Vec<_>>()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    for (room, phone) in rooms.iter().zip(&phones) {
        room.stop();
        assert!(room.playback().is_err());
        phone.lock().unwrap();
    }
}

#[test]
#[ignore = "real office outage and six-second audio health windows"]
fn conference_recovers_directly_after_the_selected_distributor_stops() {
    use crate::tests::offices::{introduce, serve_call_office};
    use mesh_talk_core::{
        discovery::Announce,
        identity::device::DeviceIdentity,
        postoffice::{IndexedPostOffice, federation::IndexedRelayEndpoint},
        storage::profile::ProfileStorageLease,
    };
    use std::time::{Duration, Instant};

    let root = tempfile::tempdir().unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (owner, peer, group) = joined_group(&a, &b);
    let speaker = owner.identity().unwrap().device_id;
    let listener = peer.identity().unwrap().device_id;
    let runtime = new_runtime().unwrap();
    let socket = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let id = Arc::new(DeviceIdentity::generate());
    let announce =
        Announce::new_post_office(&id, "Test office", socket.local_addr().unwrap().port());
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let path = root.path().join("conference.json");
    std::fs::write(
        &path,
        serde_json::json!({"bind_ip":"127.0.0.1","allowed_devices":[speaker]}).to_string(),
    )
    .unwrap();
    let endpoint = IndexedRelayEndpoint::new(office, None, None)
        .with_conference_config(&path)
        .unwrap();
    let task = serve_call_office(&runtime, id, socket, endpoint);
    introduce(&owner, &announce);
    owner
        .set_office_policy(crate::OfficePolicy {
            conference_host: Some(announce.user_id),
            ..conference_policy()
        })
        .unwrap();
    peer.set_office_policy(conference_policy()).unwrap();
    let devices = vec![speaker, listener];
    let open = |session: &MobileSession| {
        wait_for(|| {
            devices.iter().all(|d| {
                session
                    .voice_member(group.clone(), d.clone())
                    .is_ok_and(|a| a.is_some())
            })
        });
        let room = session
            .begin_conference(group.clone(), "site-fallback".into())
            .unwrap();
        room.set_roster(devices.clone()).unwrap();
        room
    };
    let publisher = open(&owner);
    let receiver = open(&peer);
    let frame = 1052i16.to_le_bytes().repeat(160);
    let pump = || {
        for p in [&owner, &peer] {
            p.inbox().unwrap();
        }
        publisher.capture(frame.clone()).unwrap();
        receiver.capture(frame.clone()).unwrap();
        (
            receiver.playback().unwrap() == frame,
            publisher.playback().unwrap() == frame,
        )
    };
    wait_for(|| pump() == (true, true));
    // Shut down the actual TCP owner and all of its UDP fanouts. Prove a
    // one-way interruption; initial direct fallback cannot pass this test.
    task.abort();
    assert!(runtime.block_on(task).unwrap_err().is_cancelled());
    let mut interrupted = 0;
    let until = Instant::now() + Duration::from_secs(3);
    while interrupted < 10 {
        match pump() {
            (true, _) => interrupted = 0,
            (false, true) => interrupted += 1,
            _ => (),
        }
        assert!(
            Instant::now() < until,
            "selected distributor was not carrying the track"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    wait_for(|| pump() == (true, true));
    owner.set_office_policy(conference_policy()).unwrap();
    assert!(publisher.capture(frame.clone()).is_err());
    assert!(publisher.playback().is_err());
    owner.lock().unwrap();
    peer.lock().unwrap();
}
