//! Fetch a short-lived TURN allocation credential from a locally pinned office.
use super::*;
use crate::postoffice::turn;

impl Node {
    /// Returns no configuration when the pinned service is unavailable. ICE can
    /// still select a host path. No peer-supplied address initiates this lookup.
    pub async fn call_turn_credentials(&self, office: &str) -> Option<String> {
        if self.physical_lan_only() {
            return None;
        }
        let generation = self
            .privacy
            .generation
            .load(std::sync::atomic::Ordering::Acquire);
        // Cached identities alone do not establish a directly reachable office.
        // Subscribe before the first read so a cold-start announcement cannot be lost.
        let mut changes = self.subscribe_roster_changes();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(18);
        let peer = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                if self.physical_lan_only()
                    || self
                        .privacy
                        .generation
                        .load(std::sync::atomic::Ordering::Acquire)
                        != generation
                {
                    return None;
                }
                let candidate = self
                    .roster
                    .lock()
                    .expect("roster lock not poisoned")
                    .get(office)
                    .cloned();
                if let Some(peer) = candidate {
                    if !peer.post_office || !self.relay_send_allowed(&peer.public) {
                        return None;
                    }
                    if peer.has_direct_route() {
                        return Some(peer);
                    }
                }
                changes.changed().await.ok()?;
            }
        })
        .await
        .ok()??;
        let permitted = || {
            !self.physical_lan_only()
                && self.relay_send_allowed(&peer.public)
                && self
                    .privacy
                    .generation
                    .load(std::sync::atomic::Ordering::Acquire)
                    == generation
        };
        // A busy cold runtime can spend several seconds in authenticated route
        // admission. Leave unused discovery time available for the exchange.
        tokio::time::timeout_at(deadline, async {
            let mut channel = self
                .privacy_dial_interactive(peer.addr, &peer.public)
                .await
                .ok()?;
            channel
                .send_if(turn::REQUEST, |commit| {
                    if !permitted() {
                        return Err(crate::transport::TransportError::AdmissionDenied);
                    }
                    commit()
                })
                .await
                .ok()?;
            let response = channel.recv().await.ok()?;
            decode_response(response, permitted)
        })
        .await
        .ok()
        .flatten()
    }
}

fn decode_response(response: Vec<u8>, permitted: impl FnOnce() -> bool) -> Option<String> {
    if response.len() > 8192 || response == turn::DENIED || !permitted() {
        return None;
    }
    String::from_utf8(response).ok()
}

#[test]
fn turn_response_requires_permission_and_accepts_only_bounded_text() {
    assert_eq!(
        decode_response(vec![b'x'; 8192], || true).unwrap().len(),
        8192
    );
    for response in [vec![b'x'; 8193], turn::DENIED.to_vec(), vec![0xff]] {
        assert!(decode_response(response, || true).is_none());
    }
    assert!(decode_response(b"valid".to_vec(), || false).is_none());
}
