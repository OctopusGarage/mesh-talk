//! Only the paired endpoint opens these commands. No browser frames reach the peer.
use super::{BrowserAccess, PublicIdentity};
use crate::node::{DeliveryStatus, MessageDestination, NodeError, OutgoingMessageRequest};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

const DOMAIN: &[u8] = b"mesh-talk-phone-account-v1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    target: String,
    account: String,
    send: Option<SendText>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendText {
    id: String,
    text: String,
}

impl BrowserAccess {
    fn authorize_target(
        &self,
        device: &PublicIdentity,
        command: &Command,
    ) -> Result<(), NodeError> {
        self.require_certified(device)?;
        if command.account == self.node.account_id()
            || self
                .recipient_proof(&command.target)
                .and_then(|a| a.account_id())
                .as_ref()
                != Some(&command.account)
        {
            return Err(NodeError::Authorization("phone destination denied".into()));
        }
        Ok(())
    }

    pub(crate) async fn account_command(
        &self,
        device: PublicIdentity,
        nonce: [u8; 32],
        sealed: Vec<u8>,
        signature: [u8; 64],
    ) -> Result<String, NodeError> {
        let denied = || NodeError::Authorization("phone command denied".into());
        self.authenticate(&device, nonce, DOMAIN, &sealed, signature)?;
        let _grant = self.granted(&device).await?;
        let bytes = crate::dm::open(&self.node.identity, &device.x25519_pub, &sealed)
            .map_err(|_| denied())?;
        let command: Command =
            serde_json::from_slice(bytes.strip_prefix(DOMAIN).ok_or_else(denied)?)
                .map_err(|_| denied())?;
        let mut accepted = None;
        if let Some(send) = &command.send {
            if send.text.is_empty() || send.text.len() > 8192 {
                return Err(denied());
            }
            let mut id = [0; 32];
            hex::decode_to_slice(&send.id, &mut id).map_err(|_| denied())?;
            let request = OutgoingMessageRequest {
                request_id: Sha256::new()
                    .chain_update(DOMAIN)
                    .chain_update(device.ed25519_pub)
                    .chain_update(id)
                    .finalize()
                    .into(),
                destination: MessageDestination::Account(command.account.clone()),
                text: send.text.as_bytes().to_vec(),
                reply_to: None,
                expires_at_ms: None,
            };
            let result = self
                .node
                .enqueue_message_once_if(&request, |accept| {
                    self.authorize_target(&device, &command)?;
                    accept()
                })
                .await?;
            accepted = Some(result.message_id);
            // The durable delivery owner continues after this bounded initial attempt.
            let _ = tokio::time::timeout(
                Duration::from_secs(4),
                self.node.flush_delivery(result.message_id),
            )
            .await;
        }
        let _privacy = self.node.privacy.gate.read().await;
        self.authorize_target(&device, &command)?;
        let now = Instant::now();
        let online = self
            .node
            .roster
            .lock()
            .expect("roster")
            .peer_records()
            .any(|p| {
                !p.post_office
                    && p.account_id.as_ref() == Some(&command.account)
                    && p.presence_deadline(now).is_some()
            });
        let delivered = |id| self.node.delivery_status(id) == Some(DeliveryStatus::Delivered);
        let messages = if accepted.is_some() {
            Vec::new()
        } else {
            self.node
                .account_history(&command.account, 32)?
                .into_iter()
                .filter(|m| {
                    !m.recalled
                        && m.file.is_none()
                        && m.protection.is_none()
                        && m.expires_at_ms.is_none()
                        && m.text.len() <= 8192
                })
                .filter_map(|m| {
                    let text = String::from_utf8(m.text).ok()?;
                    Some(serde_json::json!({
                        "id": m.id.to_hex(), "clock": m.wall_clock, "text": text,
                        "own": m.from_me, "delivered": m.from_me && delivered(m.id)
                    }))
                })
                .collect()
        };
        let reply = serde_json::json!({
            "nonce":hex::encode(nonce),"account":command.account, "online":online,
            "accepted":accepted.map(|id| id.to_hex()), "delivered":accepted.is_some_and(delivered),
            "messages":messages
        });
        let mut plaintext = DOMAIN.to_vec();
        serde_json::to_writer(&mut plaintext, &reply).map_err(|_| denied())?;
        let reply = crate::dm::seal(&self.node.identity, &device.x25519_pub, &plaintext)
            .map_err(|_| denied())?;
        Ok(hex::encode(reply))
    }
}
