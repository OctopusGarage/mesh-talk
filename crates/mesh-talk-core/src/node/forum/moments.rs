//! Dedicated direct exchange. Index is complete, content is immutable and
//! requested by digest. No reader can serve another author's cached copies.
use super::*;
use crate::node::forum_store::moments::decode_payload;
use sha2::{Digest, Sha256};

const CHUNK: usize = 16 * 1024;
const MAX_ITEM: usize = 576 * 1024;

fn parse_ids(bytes: &[u8], limit: usize) -> Result<Vec<String>, NodeError> {
    if bytes.len() > limit * 68 + 2 {
        return Err(unavailable());
    }
    let ids: Vec<String> = serde_json::from_slice(bytes).map_err(|_| unavailable())?;
    if ids.len() > limit
        || ids
            .iter()
            .any(|id| id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(unavailable());
    }
    Ok(ids)
}

impl Node {
    pub(in crate::node) async fn serve_moments(&self, channel: &mut Channel) {
        let _ = tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let link = ForumLink::new(self, channel, false)?;
            if !link.authorized(self, false) {
                return Err(unavailable());
            }
            let key = (
                link.direct.account_id().to_owned(),
                link.direct.device_id().to_owned(),
            );
            let grant = self
                .moment_grants
                .lock()
                .expect("moment grants")
                .get(&key)
                .cloned()
                .ok_or_else(unavailable)?;
            let check = |commit: &mut dyn FnMut() -> Result<(), TransportError>| {
                if !link.authorized(self, false) {
                    return Err(TransportError::AdmissionDenied);
                }
                let grants = self.moment_grants.lock().expect("moment grants");
                if grants.get(&key) != Some(&grant) {
                    return Err(TransportError::AdmissionDenied);
                }
                commit()
            };
            let ids = self.moment_index(&grant)?;
            let index = serde_json::to_vec(&ids).map_err(|_| unavailable())?;
            channel
                .send_if(&index, check)
                .await
                .map_err(|_| unavailable())?;
            let wanted = parse_ids(&channel.recv().await.map_err(|_| unavailable())?, 4)?;
            for id in wanted {
                if !ids.contains(&id) {
                    return Err(unavailable());
                }
                let data = self.moment_content(&id)?;
                channel
                    .send_if(&(data.len() as u32).to_be_bytes(), check)
                    .await
                    .map_err(|_| unavailable())?;
                for chunk in data.chunks(CHUNK) {
                    channel
                        .send_if(chunk, check)
                        .await
                        .map_err(|_| unavailable())?;
                }
            }
            Ok::<_, NodeError>(())
        })
        .await;
    }

    pub async fn refresh_moments(&self, device: &str) -> Result<(bool, bool), NodeError> {
        self.moments_reader()
            .ok_or_else(unavailable)?
            .refresh(device)
            .await
    }

    pub(in crate::node) async fn read_moments(
        &self,
        device: &str,
    ) -> Result<(bool, bool), NodeError> {
        tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            // Same-device exchanges serialize through commit. Fixed stripes bound lock storage.
            let stripe =
                usize::from(Sha256::digest(device.as_bytes())[0]) % self.moment_refresh_locks.len();
            let _device = self.moment_refresh_locks[stripe].lock().await;
            let _reader = self
                .forum_readers
                .acquire()
                .await
                .map_err(|_| unavailable())?;
            let (link, mut channel) = self.forum_open(device, false).await?;
            let author = link.direct.account_id().to_owned();
            if author == self.account_id() || device != link.direct.device_id() {
                return Err(unavailable());
            }
            link.send(self, &mut channel, forum::MOMENTS_PROBE, false)
                .await?;
            let ids = parse_ids(&channel.recv().await.map_err(|_| unavailable())?, 64)?;
            let (wanted, more) = self.missing_moments(&author, device, &ids)?;
            link.send(
                self,
                &mut channel,
                &serde_json::to_vec(&wanted).map_err(|_| unavailable())?,
                false,
            )
            .await?;
            let mut items = Vec::new();
            for id in wanted {
                let header = channel.recv().await.map_err(|_| unavailable())?;
                let size =
                    u32::from_be_bytes(header.as_slice().try_into().map_err(|_| unavailable())?)
                        as usize;
                let bytes = crate::node::content::receive_frames(
                    &mut channel,
                    size,
                    MAX_ITEM,
                    CHUNK,
                    || link.authorized(self, false),
                )
                .await
                .map_err(|_| unavailable())?;
                if hex::encode(Sha256::digest(&bytes)) != id {
                    return Err(unavailable());
                }
                let payload = decode_payload(&bytes)?;
                payload.validate()?;
                items.push((id, payload.stamp, bytes));
            }
            if !link.authorized(self, false) {
                return Err(unavailable());
            }
            let changed = self.cache_moments(&author, device, &ids, items)?;
            Ok((changed, more))
        })
        .await
        .map_err(|_| unavailable())?
    }
}
