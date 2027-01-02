//! Isolated real-interface listeners. Pair using public announcements,
//! optional UDP endpoints and phase markers on a trusted control channel.
use super::*;
use crate::discovery::{
    UpdateOutcome,
    announce::{decode, encode},
    service,
};
use std::io::Write;
use tokio::net::UdpSocket;

pub(super) fn line() -> String {
    let mut text = String::new();
    assert_ne!(
        std::io::stdin().read_line(&mut text).unwrap(),
        0,
        "control channel closed"
    );
    text.trim().to_string()
}

pub(super) fn signal(s: &str) {
    println!("FORUM_TEST {s}");
    std::io::stdout().flush().unwrap();
}

pub(super) struct Host {
    pub node: Arc<Node>,
    pub other: Announce,
    pub physical: bool,
    pub server: tokio::task::JoinHandle<()>,
}

pub(super) enum Presence {
    Seeded,
    Unicast,
}

// The capacity scan can outlive a single observation. Use the normal
// announcement scheduler and admit only datagrams from this leg's peer.
// Cancelling the server drops both discovery futures and their socket.
async fn serve_lan(
    node: Arc<Node>,
    tcp: TcpListener,
    socket: UdpSocket,
    own: Announce,
    other: &Announce,
    remote: SocketAddr,
) -> tokio::task::JoinHandle<()> {
    let local = tcp.local_addr().unwrap();
    let udp = Arc::new(socket);
    let expected = encode(other);
    let (ready, observed) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let receive = async {
            let mut ready = Some(ready);
            let mut buf = [0; 2048];
            loop {
                let (n, source) = match udp.recv_from(&mut buf).await {
                    Ok(packet) => packet,
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::ConnectionRefused
                                | std::io::ErrorKind::ConnectionReset
                        ) =>
                    {
                        continue;
                    }
                    Err(e) => panic!("LAN receive failed: {e}"),
                };
                if source != remote
                    || buf[..n] != expected[..]
                    || !node.direct_physical_link(local, source)
                {
                    continue;
                }
                let outcome =
                    service::handle_datagram(&node.roster, &buf[..n], source, &node.user_id());
                assert_ne!(outcome, UpdateOutcome::Rejected);
                if let Some(tx) = ready.take() {
                    tx.send(()).unwrap();
                }
            }
        };
        tokio::select! {
            _ = receive => panic!("LAN receive loop ended"),
            _ = service::run_broadcast(udp.clone(), service::shared_announce(&own), remote, Duration::from_secs(2), None) => panic!("LAN sender ended"),
            _ = node.clone().run_inbound_connections_for_test(tcp) => panic!("forum listener ended"),
        }
    });
    tokio::time::timeout(Duration::from_secs(12), observed)
        .await
        .expect("no signed LAN datagram from paired host")
        .unwrap();
    server
}

pub(super) async fn connect(
    dir: &Path,
    key: DeviceIdentity,
    account: Account,
    peer_variable: &str,
    presence: Presence,
) -> Host {
    let local = std::env::var("MESH_FORUM_TEST_LOCAL")
        .unwrap()
        .parse::<Ipv4Addr>()
        .unwrap();
    let peer = std::env::var(peer_variable)
        .unwrap()
        .parse::<Ipv4Addr>()
        .unwrap();
    let socket = TcpListener::bind((local, 0)).await.unwrap();
    let own = Announce::new_with_account(
        &key,
        &account,
        "forum-test",
        socket.local_addr().unwrap().port(),
    );
    let proof = hex::encode(encode(&own));
    let (other, udp) = match presence {
        Presence::Seeded => {
            signal(&proof);
            (line(), None)
        }
        Presence::Unicast => {
            // Windows can exclude a UDP range while assigning the same
            // numbers to TCP. Let the OS allocate each port independently.
            let socket = UdpSocket::bind((local, 0)).await.unwrap();
            signal(&format!("{} {proof}", socket.local_addr().unwrap().port()));
            let payload = line();
            let (port, proof) = payload.split_once(' ').unwrap();
            let port = port.parse::<u16>().unwrap();
            assert_ne!(port, 0);
            (
                proof.to_owned(),
                Some((socket, SocketAddr::from((peer, port)))),
            )
        }
    };
    let other = decode(&hex::decode(other).unwrap()).unwrap();
    let (node, _, _) = node_with_files(dir, key, account, &other);
    node.set_forum_host_guard(|| true);
    node.configure_privacy(dir, "pw", &own, Arc::new(DiscoveryVisibility::new(true)))
        .unwrap();
    let remote = SocketAddr::from((peer, other.tcp_port));
    let physical = node.direct_physical_link(socket.local_addr().unwrap(), remote);
    node.roster.lock().unwrap().forget(&other.public());
    let server = match udp {
        None => {
            let mut roster = node.roster.lock().unwrap();
            if physical {
                roster.update(&other, peer.into(), &node.user_id());
            } else {
                roster.update_routed(&other, peer.into(), &node.user_id());
            }
            drop(roster);
            tokio::spawn(node.clone().run_inbound_connections_for_test(socket))
        }
        Some((udp, endpoint)) => {
            assert!(physical);
            serve_lan(node.clone(), socket, udp, own, &other, endpoint).await
        }
    };
    Host {
        node,
        other,
        physical,
        server,
    }
}
