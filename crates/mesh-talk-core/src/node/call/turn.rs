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
        let peer = self.routing_peer(office)?;
        if !peer.post_office || !peer.has_direct_route() || !self.relay_send_allowed(&peer.public) {
            return None;
        }
        let generation = self
            .privacy
            .generation
            .load(std::sync::atomic::Ordering::Acquire);
        let permitted = || {
            !self.physical_lan_only()
                && self.relay_send_allowed(&peer.public)
                && self
                    .privacy
                    .generation
                    .load(std::sync::atomic::Ordering::Acquire)
                    == generation
        };
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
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
            if response.len() > 8192 || response == turn::DENIED || !permitted() {
                return None;
            }
            String::from_utf8(response).ok()
        })
        .await
        .ok()
        .flatten()
    }
}
