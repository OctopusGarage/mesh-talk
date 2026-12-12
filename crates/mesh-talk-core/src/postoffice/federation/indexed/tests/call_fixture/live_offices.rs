//! Opt-in acceptance using operator-specified running offices and ephemeral clients.
use super::*;
use crate::discovery::query;
use tokio::net::UdpSocket;

async fn discover(pin: &str, address: SocketAddr) -> Announce {
    let socket = UdpSocket::bind("0.0.0.0:0").await.unwrap();
    let proof = tokio::time::timeout(Duration::from_secs(15), async {
        let mut data = [0; 4096];
        loop {
            let nonce = uuid::Uuid::new_v4().into_bytes();
            socket
                .send_to(&query::encode_query(nonce), address)
                .await
                .unwrap();
            let reply = tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    let (size, source) = socket.recv_from(&mut data).await.unwrap();
                    if source == address
                        && let Some(proof) = query::decode_response(&data[..size], nonce)
                    {
                        return proof;
                    }
                }
            })
            .await;
            if let Ok(proof) = reply {
                return proof;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("discovery timed out for pinned office {address}"));
    assert!(proof.post_office);
    assert_eq!(proof.user_id, pin);
    proof
}

async fn observe(sites: &[(&str, SocketAddr); 2]) -> [Announce; 2] {
    let first = discover(sites[0].0, sites[0].1).await;
    let second = if sites[0].1 == sites[1].1 {
        assert_eq!(sites[0].0, sites[1].0);
        first.clone()
    } else {
        discover(sites[1].0, sites[1].1).await
    };
    [first, second]
}

pub(super) async fn serve(configuration: &str) {
    let sites: [(&str, SocketAddr); 2] = configuration
        .split(',')
        .map(|site| {
            let (pin, socket) = site.split_once('@').expect("device-id@discovery-socket");
            (pin, socket.parse::<SocketAddr>().unwrap())
        })
        .collect::<Vec<_>>()
        .try_into()
        .expect("two office site entries");
    let roots = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let mut clients = Vec::new();
    let mut observations = Vec::new();
    for (((_, address), root), proof) in sites.iter().zip(&roots).zip(observe(&sites).await) {
        let (node, roster, _) =
            participant_with_office(root.path(), DeviceIdentity::generate(), proof, *address);
        clients.push(node);
        observations.push(roster);
    }
    let nodes: [Arc<Node>; 2] = clients.try_into().ok().unwrap();
    let refresh = async || {
        for (i, ((_, address), proof)) in sites.iter().zip(observe(&sites).await).enumerate() {
            observations[i]
                .lock()
                .unwrap()
                .update(&proof, address.ip(), &nodes[i].user_id());
            nodes[i].refresh_bridge_directory().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(100), async {
        loop {
            for node in &nodes {
                node.refresh_bridge_directory().await;
            }
            if (0..2).all(|i| {
                let remote = observations[i]
                    .lock()
                    .unwrap()
                    .get(&nodes[1 - i].user_id())
                    .cloned();
                remote.is_some_and(|peer| {
                    !peer.has_direct_route() && nodes[i].has_relay_call_route(&peer)
                })
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(6)).await;
            refresh().await;
        }
    })
    .await
    .expect("both clients need an authenticated relay-only route");
    let upkeep = async {
        loop {
            tokio::time::sleep(Duration::from_secs(7)).await;
            refresh().await;
        }
    };
    tokio::select! {
        () = serve_browser(nodes.clone(), [sites[0].0.to_owned(),sites[1].0.to_owned()])=> {},
        () = upkeep=>unreachable!(),
    }
}
