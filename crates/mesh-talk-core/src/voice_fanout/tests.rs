use super::*;

fn local() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

async fn relay() -> FanoutRelay {
    FanoutRelay::bind(local(), Duration::from_secs(60))
        .await
        .unwrap()
}

async fn connected(relay: &FanoutRelay) -> UdpSocket {
    let socket = UdpSocket::bind(local()).await.unwrap();
    socket.connect(relay.local_addr()).await.unwrap();
    socket
}

async fn listener(relay: &FanoutRelay) -> (UdpSocket, Capability) {
    let key = relay.subscribe().unwrap();
    let socket = connected(relay).await;
    bind_subscriber(&socket, &key).await.unwrap();
    (socket, key)
}

async fn packet(socket: &UdpSocket) -> Vec<u8> {
    let mut buffer = [0; wire::MAX_PACKET + 1];
    let n = tokio::time::timeout(Duration::from_secs(2), socket.recv(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    buffer[..n].to_vec()
}

async fn quiet(socket: &UdpSocket) {
    assert!(
        tokio::time::timeout(Duration::from_millis(40), socket.recv(&mut [0; 2048]))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn udp_one_upload_serves_two_sites_and_revokes_one_listener() {
    let source = relay().await;
    let site = relay().await;
    let upstream = source.subscribe().unwrap();
    site.attach_upstream(source.local_addr(), upstream.clone())
        .await
        .unwrap();
    let (local_socket, local_key) = listener(&source).await;
    let (first, first_key) = listener(&site).await;
    let (second, second_key) = listener(&site).await;
    let sender = connected(&source).await;
    let media = publish_packet(&source.publisher(), 10, b"sealed").unwrap();
    sender.send(&media).await.unwrap();
    for (socket, key) in [
        (&local_socket, &local_key),
        (&first, &first_key),
        (&second, &second_key),
    ] {
        assert_eq!(
            receive_packet(key, &packet(socket).await),
            Some((10, &b"sealed"[..]))
        );
    }
    sender.send(&media).await.unwrap();
    quiet(&local_socket).await;
    site.revoke(&first_key);
    sender
        .send(&publish_packet(&source.publisher(), 11, b"new").unwrap())
        .await
        .unwrap();
    assert_eq!(
        receive_packet(&second_key, &packet(&second).await),
        Some((11, &b"new"[..]))
    );
    quiet(&first).await;
    source.revoke(&upstream);
    sender
        .send(&publish_packet(&source.publisher(), 12, b"newer").unwrap())
        .await
        .unwrap();
    quiet(&second).await;
    let address = site.local_addr();
    site.shutdown().await;
    assert!(UdpSocket::bind(address).await.is_ok());
}

#[tokio::test]
async fn site_selects_a_separate_udp_endpoint_for_its_upstream() {
    let source = relay().await;
    let site = relay().await;
    let key = source.subscribe().unwrap();
    site.attach_upstream(source.local_addr(), key.clone())
        .await
        .unwrap();
    let observed = || {
        source.track.lock().unwrap().subscribers[&key.selector()]
            .endpoint
            .unwrap()
    };
    let upstream_endpoint = observed();
    assert_ne!(upstream_endpoint, site.local_addr());
    site.attach_upstream(source.local_addr(), key.clone())
        .await
        .unwrap();
    assert_eq!(observed(), upstream_endpoint);
    site.shutdown().await;
    assert!(UdpSocket::bind(upstream_endpoint).await.is_ok());
}

#[tokio::test]
async fn unauthorized_sender_and_replayed_binding_cannot_redirect_audio() {
    let relay = relay().await;
    let key = relay.subscribe().unwrap();
    let listener = connected(&relay).await;
    let attacker = connected(&relay).await;
    listener.send(&bind_request(&key)).await.unwrap();
    let response = bind_response(&key, &packet(&listener).await).unwrap();
    attacker.send(&response).await.unwrap();
    let sender = connected(&relay).await;
    let media = publish_packet(&relay.publisher(), 0, b"opaque").unwrap();
    sender.send(&media).await.unwrap();
    quiet(&attacker).await;
    listener.send(&response).await.unwrap();
    assert!(bind_ready(&key, &packet(&listener).await));
    let fake = publish_packet(&key, 1, b"forged").unwrap();
    sender.send(&fake).await.unwrap();
    quiet(&listener).await;
    let mut tampered = publish_packet(&relay.publisher(), 1, b"opaque").unwrap();
    *tampered.last_mut().unwrap() ^= 1;
    sender.send(&tampered).await.unwrap();
    quiet(&listener).await;
    sender
        .send(&publish_packet(&relay.publisher(), 1, b"opaque").unwrap())
        .await
        .unwrap();
    assert_eq!(
        receive_packet(&key, &packet(&listener).await),
        Some((1, &b"opaque"[..]))
    );
    quiet(&attacker).await;
}

#[tokio::test]
async fn expired_worker_releases_port_and_refuses_new_subscriptions() {
    let relay = FanoutRelay::bind(local(), Duration::from_millis(20))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(relay.subscribe().is_err());
    assert!(UdpSocket::bind(relay.local_addr()).await.is_ok());
}

#[tokio::test]
async fn fifth_site_drops_frame_at_hop_limit() {
    let mut sites = vec![relay().await];
    for _ in 0..MAX_HOPS {
        let next = relay().await;
        let previous = sites.last().unwrap();
        next.attach_upstream(previous.local_addr(), previous.subscribe().unwrap())
            .await
            .unwrap();
        sites.push(next);
    }
    let (at_limit, key) = listener(&sites[usize::from(MAX_HOPS) - 1]).await;
    let (beyond, _) = listener(sites.last().unwrap()).await;
    let first = &sites[0];
    connected(first)
        .await
        .send(&publish_packet(&first.publisher(), 1, b"sealed").unwrap())
        .await
        .unwrap();
    assert_eq!(
        receive_packet(&key, &packet(&at_limit).await),
        Some((1, &b"sealed"[..]))
    );
    quiet(&beyond).await;
}

#[tokio::test]
async fn peak_subscriptions_and_oversize_media_are_bounded() {
    let relay = relay().await;
    let mut grants = Vec::new();
    for _ in 0..MAX_SUBSCRIBERS {
        grants.push(relay.subscribe().unwrap());
    }
    assert!(relay.subscribe().is_err());
    relay.revoke(&grants[0]);
    assert!(relay.subscribe().is_ok());
    assert!(publish_packet(&relay.publisher(), 1, &[0; MAX_MEDIA_BYTES + 1]).is_err());
    assert!(publish_packet(&relay.publisher(), 1, &[]).is_err());
}

#[tokio::test]
async fn endpoint_proof_covers_role_and_fresh_client_challenge() {
    let relay = relay().await;
    let socket = connected(&relay).await;
    let publisher = relay.publisher();
    verify_endpoint(&socket, &publisher).await.unwrap();
    let subscriber = relay.subscribe().unwrap();
    verify_endpoint(&socket, &subscriber).await.unwrap();

    let impostor = UdpSocket::bind(local()).await.unwrap();
    let impostor_addr = impostor.local_addr().unwrap();
    let client = UdpSocket::bind(local()).await.unwrap();
    client.connect(impostor_addr).await.unwrap();
    // A genuine signed reply to an older probe cannot prove this endpoint.
    let replay = wire::envelope(&publisher, wire::PROOF, &[7; 16]);
    let responder = tokio::spawn(async move {
        for _ in 0..2 {
            let (_, source) = impostor.recv_from(&mut [0; 128]).await.unwrap();
            impostor.send_to(&replay, source).await.unwrap();
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    });
    assert_eq!(
        verify_endpoint(&client, &publisher)
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
    responder.abort();
    let _ = responder.await;
}

#[tokio::test]
async fn cascade_delivers_reordered_audio_once_and_rejects_old_frames() {
    let source = relay().await;
    let site = relay().await;
    site.attach_upstream(source.local_addr(), source.subscribe().unwrap())
        .await
        .unwrap();
    let (receiver, key) = listener(&site).await;
    let sender = connected(&source).await;
    let publisher = source.publisher();
    for seq in [100, 102, 101, 101, 39, 38, 102, 167, 103, 166, 166] {
        sender
            .send(&publish_packet(&publisher, seq, b"sealed").unwrap())
            .await
            .unwrap();
    }
    for seq in [100, 102, 101, 39, 167, 166] {
        assert_eq!(
            receive_packet(&key, &packet(&receiver).await),
            Some((seq, &b"sealed"[..]))
        );
    }
    quiet(&receiver).await;
}
