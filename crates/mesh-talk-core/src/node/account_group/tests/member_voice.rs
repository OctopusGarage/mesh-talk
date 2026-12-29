//! Stdio replaces desktop IPC in the opt-in three-browser member-path test.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};

fn meeting_fixture(
    ips: &[std::net::IpAddr],
) -> (tempfile::TempDir, [Arc<Node>; 3], ConversationId) {
    let tmp = tempfile::tempdir().unwrap();
    let nodes = [0, 1, 2].map(|i| node(&tmp.path().join(i.to_string()), &Account::generate()));
    let host = &nodes[0];
    let genesis = Event::new(
        &host.identity,
        new_channel_id(),
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Three participants".into(),
            members: nodes.iter().map(|n| n.identity.public()).collect(),
            epoch: 0,
            owner: host.user_id(),
        }
        .encode(),
    );
    for (i, n) in nodes.iter().enumerate() {
        n.set_relay_calls_enabled(true);
        for (j, peer) in nodes.iter().enumerate().filter(|(j, _)| i != *j) {
            n.roster
                .lock()
                .unwrap()
                .update(&peer.own_group_proof(), ips[j], &n.user_id());
            if i != 0 && j != 0 {
                n.roster.lock().unwrap().forget(&peer.identity.public());
            }
        }
        install(n, &genesis);
    }
    (tmp, nodes, genesis.conversation_id)
}

#[tokio::test]
#[ignore = "stdio host for three-browser meeting path acceptance"]
async fn browser_member_media_host() {
    let Ok(ips) = std::env::var("MESH_TEST_GROUP_IPS") else {
        return;
    };
    let ips: Vec<std::net::IpAddr> = ips.split(',').map(|x| x.parse().unwrap()).collect();
    assert_eq!(ips.len(), 3);
    let (_tmp, nodes, group) = meeting_fixture(&ips);
    fn reply(value: Value) {
        use std::io::Write;
        println!("\nmesh-call {value}");
        std::io::stdout().flush().unwrap();
    }
    reply(json!(nodes.each_ref().map(|n| n.user_id())));

    let (lock, _) = tokio::sync::watch::channel(());
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await.unwrap() {
        let v: Value = serde_json::from_str(&line).unwrap();
        let site = v["site"].as_u64().unwrap_or(0) as usize;
        let n = &nodes[site];
        let r = &v["args"];
        let group_id = hex::encode(group.as_bytes());
        let result = match v["op"].as_str().unwrap() {
            "create_group" => json!(group_id),
            "member" if v["group"] == group_id => json!(
                n.group_voice_member(group, v["device"].as_str().unwrap())
                    .unwrap()
            ),
            "group_voice_media_grant" if r["group"] == group_id => {
                serde_json::from_value(r["grant"].clone())
                    .ok()
                    .and_then(|grant| n.meeting_media_grant(group, grant, lock.subscribe()).ok())
                    .map_or(Value::Null, |a| json!([a.ip().to_string(), a.port()]))
            }
            "group_voice_media_retire" if r["group"] == group_id => {
                n.retire_meeting_media(group, r["meeting"].as_str().unwrap(), r["device"].as_str());
                json!(true)
            }
            "group_voice_envelope" if r["request"]["group"] == group_id => {
                let r = &r["request"];
                let meeting = r["meeting"].as_str().unwrap();
                let peer = r["peer"].as_str().unwrap();
                let data = r["data"].as_str().unwrap();
                match r["direction"].as_str().unwrap() {
                    "seal" => n
                        .seal_group_voice_signal(group, meeting, peer, data.as_bytes())
                        .ok()
                        .map_or(Value::Null, |b| json!(STANDARD.encode(b))),
                    "open" => STANDARD
                        .decode(data)
                        .ok()
                        .and_then(|b| n.open_group_voice_signal(group, meeting, peer, &b).ok())
                        .map_or(Value::Null, |b| json!(String::from_utf8(b).unwrap())),
                    _ => Value::Null,
                }
            }
            _ => Value::Null,
        };
        reply(result);
    }
}

#[tokio::test]
async fn member_udp_path_needs_both_ice_grants_and_pins_their_udp_ports() {
    verify_media_retirement(false).await;
}

#[tokio::test]
async fn network_assistance_revokes_active_member_udp_path() {
    verify_media_retirement(true).await;
}

async fn verify_media_retirement(revoke: bool) {
    use ring::hmac;
    use tokio::{
        net::UdpSocket,
        time::{Duration, timeout},
    };
    let (_tmp, nodes, group) = meeting_fixture(&[std::net::Ipv4Addr::LOCALHOST.into(); 3]);
    let (lock, _) = tokio::sync::watch::channel(());
    let clients = [
        UdpSocket::bind("127.0.0.1:0").await.unwrap(),
        UdpSocket::bind("127.0.0.1:0").await.unwrap(),
    ];
    let names = ["userA", "userB"];
    let passwords = ["secretPasswordLongerThan22A", "secretPasswordLongerThan22B"];
    let grant = |i: usize| {
        let r = json!({"meeting":"room","connection":"connection","origin":nodes[1+i].user_id(),"target":nodes[2-i].user_id(),"ice":{"username":names[i],"password":passwords[i]}});
        nodes[0]
            .meeting_media_grant(group, serde_json::from_value(r).unwrap(), lock.subscribe())
            .unwrap()
    };
    let binding = |i: usize| {
        let username = format!("{}:{}", names[1 - i], names[i]);
        let mut req = vec![0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42];
        req.extend_from_slice(&[7; 12]);
        req.extend_from_slice(&[0, 6, 0, username.len() as u8]);
        req.extend_from_slice(username.as_bytes());
        req.resize(req.len().next_multiple_of(4), 0);
        let len = (req.len() + 24 - 20) as u16;
        req[2..4].copy_from_slice(&len.to_be_bytes());
        let tag = hmac::sign(
            &hmac::Key::new(
                hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
                passwords[1 - i].as_bytes(),
            ),
            &req,
        );
        req.extend_from_slice(&[0, 8, 0, 20]);
        req.extend_from_slice(tag.as_ref());
        req
    };
    if revoke {
        nodes[0].set_network_assistance(crate::node::NetworkAssistance {
            daily_limit_mib: 1,
            ..Default::default()
        });
    }
    let b = grant(0);
    clients[1].send_to(&binding(1), b).await.unwrap();
    let a = grant(1);
    clients[0].send_to(&binding(0), a).await.unwrap();
    clients[1].send_to(&binding(1), b).await.unwrap();
    let mut buf = [0u8; 256];
    timeout(Duration::from_secs(2), async {
        loop {
            clients[0].send_to(b"encrypted media", a).await.unwrap();
            if let Ok(Ok((n, source))) =
                timeout(Duration::from_millis(20), clients[1].recv_from(&mut buf)).await
                && &buf[..n] == b"encrypted media"
            {
                assert_eq!(source, b);
                break;
            }
        }
    })
    .await
    .unwrap();
    let outsider = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    outsider.send_to(&binding(0), a).await.unwrap();
    outsider.send_to(b"ungranted source", a).await.unwrap();
    async fn assert_not_delivered(socket: &UdpSocket, marker: &[u8]) {
        let mut datagram = [0; 256];
        let arrival = async {
            loop {
                let (n, _) = socket.recv_from(&mut datagram).await.unwrap();
                if &datagram[..n] == marker {
                    break;
                }
            }
        };
        assert!(timeout(Duration::from_millis(100), arrival).await.is_err());
    }
    assert_not_delivered(&clients[1], b"ungranted source").await;
    assert!(nodes[0].assistance_status().calls >= b"encrypted media".len() as u64);
    if revoke {
        let status = nodes[0].assistance_status();
        assert_eq!(status.daily_used, status.calls);
        nodes[0].set_network_assistance(crate::node::NetworkAssistance {
            enabled: false,
            ..Default::default()
        });
    } else {
        lock.send(()).unwrap();
    }
    tokio::task::yield_now().await;
    clients[0].send_to(b"after lock", a).await.unwrap();
    assert_not_delivered(&clients[1], b"after lock").await;
}

#[tokio::test]
async fn conference_tickets_bind_the_publisher_recipient_epoch_and_retire_on_lock() {
    verify_conference_retirement(false).await;
}

#[tokio::test]
async fn network_assistance_revokes_hosted_conference() {
    verify_conference_retirement(true).await;
}

async fn verify_conference_retirement(revoke: bool) {
    use crate::node::{ConferenceHost, ConferenceMode, ConferenceScope};
    use tokio::{
        sync::mpsc,
        time::{Duration, timeout},
    };

    let (_tmp, [host, source, listener], group) =
        meeting_fixture(&[std::net::Ipv4Addr::LOCALHOST.into(); 3]);
    listener.roster.lock().unwrap().update(
        &source.own_group_proof(),
        std::net::Ipv4Addr::LOCALHOST.into(),
        &listener.user_id(),
    );
    let (lock, _) = tokio::sync::watch::channel(());
    let scope = ConferenceScope {
        group,
        meeting: "test-conference".into(),
        stream: format!("{}.{}", source.user_id(), uuid::Uuid::new_v4()),
    };
    let grants = host
        .open_conference(
            scope.clone(),
            ConferenceHost {
                host: host.user_id(),
                listeners: vec![listener.user_id(), host.user_id()],
                upstream: None,
            },
            lock.subscribe(),
        )
        .await
        .unwrap();
    let ticket = &grants.subscribers[&listener.user_id()];
    let noop = |_: &str, _: u64, _: &[u8]| {};
    assert!(
        host.connect_conference(
            scope.clone(),
            ticket,
            ConferenceMode::Subscribe,
            lock.subscribe(),
            noop
        )
        .await
        .is_err()
    );
    assert!(
        listener
            .connect_conference(
                scope.clone(),
                ticket,
                ConferenceMode::Publish,
                lock.subscribe(),
                noop
            )
            .await
            .is_err()
    );
    let mut stale = scope.clone();
    stale.stream = format!("{}.{}", source.user_id(), uuid::Uuid::new_v4());
    assert!(
        listener
            .connect_conference(
                stale,
                ticket,
                ConferenceMode::Subscribe,
                lock.subscribe(),
                noop
            )
            .await
            .is_err()
    );
    let mut bad = ticket.as_bytes().to_vec();
    bad[3] = if bad[3] == b'0' { b'1' } else { b'0' };
    assert!(
        listener
            .connect_conference(
                scope.clone(),
                std::str::from_utf8(&bad).unwrap(),
                ConferenceMode::Subscribe,
                lock.subscribe(),
                noop
            )
            .await
            .is_err()
    );
    let output = source
        .connect_conference(
            scope.clone(),
            &grants.publisher,
            ConferenceMode::Publish,
            lock.subscribe(),
            noop,
        )
        .await
        .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    for node in [&listener, &host] {
        let tx = tx.clone();
        node.connect_conference(
            scope.clone(),
            &grants.subscribers[&node.user_id()],
            ConferenceMode::Subscribe,
            lock.subscribe(),
            move |handle, seq, bytes| {
                tx.send((handle.to_owned(), seq, bytes.to_vec())).unwrap();
            },
        )
        .await
        .unwrap();
    }
    assert!(!host.conference_forwarding(group, "test-conference").0);
    source.send_conference(&output, 1, b"sealed once").unwrap();
    let mut handles = std::collections::HashSet::new();
    for _ in 0..2 {
        let (handle, seq, bytes) = timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(handles.insert(handle));
        assert_eq!((seq, bytes.as_slice()), (1, b"sealed once".as_slice()));
    }
    assert!(host.conference_forwarding(group, "test-conference").0);
    assert!(!host.conference_forwarding(group, "other").0);
    assert!(!source.conference_forwarding(group, "test-conference").0);
    // One copy of each unseen frame survives reordering at both the relay
    // and receiving endpoint. A repeated datagram cannot reach playback twice.
    for sequence in [3, 2, 2, 4] {
        source
            .send_conference(&output, sequence, b"reordered")
            .unwrap()
    }
    let mut frames = std::collections::HashSet::new();
    for _ in 0..6 {
        let (id, sequence, bytes) = timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(handles.contains(&id) && [2, 3, 4].contains(&sequence));
        assert_eq!(bytes, b"reordered");
        assert!(frames.insert((id, sequence)), "duplicate frame");
    }
    if revoke {
        host.set_network_assistance(crate::node::NetworkAssistance {
            enabled: false,
            ..Default::default()
        });
        assert!(!host.conference_forwarding(group, "test-conference").0);
        source.set_network_assistance(crate::node::NetworkAssistance {
            receive_calls: false,
            ..Default::default()
        });
        assert!(source.send_conference(&output, 5, b"retired").is_err());
        return;
    }
    lock.send(()).unwrap();
    timeout(Duration::from_secs(2), async {
        while source.send_conference(&output, 2, b"retired").is_ok() {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
}
