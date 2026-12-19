//! Bounded, signed discovery of pinned federation peers.
use crate::discovery::Announce;
use crate::discovery::query::{decode_response, encode_query};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;

const QUERY_TIMEOUT: Duration = Duration::from_secs(4);
const QUERY_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const MAX_QUERY_DATAGRAMS: u32 = 4;

// Simulate a remote directory advertising a forwarding hint in receiver tests.
#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct GatewayProof {
    pub announce: Announce,
    pub proxy_port: u16,
}

/// Probe one explicitly configured endpoint. A fresh nonce, the remote signed
/// announcement, and the configured fingerprint all have to agree.
pub async fn query_pinned_relay(remote: SocketAddr, expected_id: &str) -> Option<Announce> {
    // A reply can be dropped by the responder's per-IP allowance even when the
    // relay is healthy. Retransmit this identity-free nonce within the existing
    // query budget; an independent nonce-derived phase avoids lockstep probes.
    let deadline = tokio::time::Instant::now() + QUERY_TIMEOUT;
    let result = tokio::time::timeout_at(deadline, async {
        let bind = match remote.ip() {
            IpAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
            IpAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
        };
        let socket = UdpSocket::bind(bind).await.ok()?;
        let nonce = uuid::Uuid::new_v4().into_bytes();
        let query = encode_query(nonce);
        // Four datagrams at most. The one-second retry base respects the
        // responder's existing per-source window; jitter is at most 250 ms.
        let retry_delay = QUERY_RETRY_INTERVAL
            + QUERY_RETRY_INTERVAL / 4 * u32::from(nonce[0]) / u32::from(u8::MAX);
        let mut retry = tokio::time::interval(retry_delay);
        retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut sent = 0;
        let mut bytes = [0u8; 2048];
        loop {
            tokio::select! {
                received = socket.recv_from(&mut bytes), if sent > 0 => {
                    let (len, source) = received.ok()?;
                    if source != remote {
                        return None;
                    }
                    let announce = decode_response(&bytes[..len], nonce)?;
                    return (announce.post_office
                        && announce.user_id == expected_id
                        && announce.account_id().is_some()
                        && announce.valid_presence())
                    .then_some(announce);
                }
                _ = retry.tick(), if sent < MAX_QUERY_DATAGRAMS => {
                    socket.send_to(&query, remote).await.ok()?;
                    sent += 1;
                }
            }
        }
    })
    .await
    .ok()
    .flatten();
    // A synchronous verification finishing late cannot turn an expired query
    // into a successful proof.
    (tokio::time::Instant::now() < deadline)
        .then_some(result)
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::query::{decode_query, encode_response};
    use crate::identity::account::Account;
    use crate::identity::device::DeviceIdentity;
    #[tokio::test]
    async fn relay_query_rejects_a_valid_proof_sent_from_another_address() {
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let expected_id = identity.user_id();
        let proof = Announce::new_post_office_with_account(&identity, &account, "remote", 47475);
        let pinned = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let pinned_addr = pinned.local_addr().unwrap();
        let unexpected = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let responder = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            let (len, source) = pinned.recv_from(&mut buf).await.unwrap();
            let nonce = decode_query(&buf[..len]).unwrap();
            unexpected
                .send_to(&encode_response(nonce, &proof, &identity).unwrap(), source)
                .await
                .unwrap();
        });
        assert!(
            query_pinned_relay(pinned_addr, &expected_id)
                .await
                .is_none()
        );
        responder.await.unwrap();
    }
}
