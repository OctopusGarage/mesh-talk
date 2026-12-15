//! Bounded pull of original revisions between currently authorized account devices.
use super::*;
use crate::transport::TransportError;
pub(in crate::node) use mesh_talk_protocol::forum::replica::PROBE;
use mesh_talk_protocol::forum::replica::{MAX_HEADER, PAGE, Record};
use mesh_talk_protocol::forum::{IMAGE_CHUNK_BYTES as CHUNK, MAX_IMAGE_BYTES, MAX_IMAGES};

fn invalid() -> NodeError {
    NodeError::Authorization("Invalid or unauthorized nearby account synchronization".into())
}

impl Node {
    fn forum_sibling_current(
        &self,
        peer: &PublicIdentity,
        proof: Option<&Announce>,
        revision: u64,
    ) -> bool {
        let (policy, current) = self.device_sync_policy_snapshot();
        policy.history
            && current == revision
            && self.forum_host_available()
            && !self
                .delivery_suspended
                .load(std::sync::atomic::Ordering::Acquire)
            && proof.is_none_or(|proof| {
                proof.public() == *peer
                    && proof.valid_presence()
                    && !proof.post_office
                    && self.account_group_binding_current(proof)
            })
            && self.account_private_sibling_current(peer)
            && self.account_allowed(peer, proof)
    }

    async fn send_forum_replica_frame(
        &self,
        channel: &mut SecureChannel<TcpStream>,
        revision: u64,
        data: &[u8],
    ) -> Result<(), NodeError> {
        let peer = channel.peer_identity().clone();
        let proof = channel.peer_announcement().cloned();
        channel
            .send_if(data, |commit| {
                if !self.forum_sibling_current(&peer, proof.as_ref(), revision) {
                    return Err(TransportError::AdmissionDenied);
                }
                commit()
            })
            .await
            .map_err(transport)
    }

    pub(in crate::node) async fn serve_forum_replica(
        self: &Arc<Self>,
        channel: &mut SecureChannel<TcpStream>,
        request: &[u8],
    ) -> Result<(), NodeError> {
        let revision = self.device_sync_policy_snapshot().1;
        if channel.pairing_only()
            || !channel.io_admitted()
            || !self.forum_sibling_current(
                channel.peer_identity(),
                channel.peer_announcement(),
                revision,
            )
        {
            return Err(invalid());
        }
        let (ordinal, hash) = request
            .strip_prefix(PROBE)
            .and_then(|v| v.split_at_checked(8))
            .ok_or_else(invalid)?;
        let mut cursor = i64::from_be_bytes(ordinal.try_into().map_err(|_| invalid())?);
        let hash = hash.try_into().map_err(|_| invalid())?;
        if cursor < 0 {
            return Err(invalid());
        }
        // A restored source may reuse ordinals. Validate the exact record at
        // the checkpoint before continuing, even across profile restarts.
        if !self
            .account_blocking(move |n| Ok(n.forum_store.replica_cursor_valid(cursor, hash)?))
            .await?
        {
            self.send_forum_replica_frame(channel, revision, b"reset")
                .await?;
            cursor = 0;
        }
        for _ in 0..PAGE {
            let record = self
                .account_blocking(move |node| {
                    let Some((cursor, operation, body)) = node
                        .forum_store
                        .replica_record_after(&node.identity, cursor)?
                    else {
                        return Ok(None);
                    };
                    let images = body
                        .as_deref()
                        .filter(|body| {
                            mesh_talk_protocol::forum::is_signed_markdown(&operation.summary, body)
                        })
                        .map(|body| node.forum_store.replica_images(body))
                        .transpose()?
                        .unwrap_or_default();
                    let sizes = images.iter().map(|image| image.len() as u32).collect();
                    Ok(Some((
                        Record {
                            cursor,
                            operation,
                            body,
                            sizes,
                        },
                        images,
                    )))
                })
                .await?;
            let Some((record, images)) = record else {
                return self
                    .send_forum_replica_frame(channel, revision, b"done")
                    .await;
            };
            cursor = record.cursor;
            let bytes = bincode::options()
                .with_limit(MAX_HEADER)
                .serialize(&record)
                .map_err(|_| invalid())?;
            self.send_forum_replica_frame(channel, revision, &bytes)
                .await?;
            for image in images {
                for chunk in image.chunks(CHUNK) {
                    self.send_forum_replica_frame(channel, revision, chunk)
                        .await?;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn pull_forum_replica(
        self: &Arc<Self>,
        peer: &PeerRecord,
    ) -> Result<bool, NodeError> {
        let revision = self.device_sync_policy_snapshot().1;
        if !self.forum_sibling_current(&peer.public, None, revision) {
            return Ok(false);
        }
        let mut channel = self
            .privacy_dial(peer.addr, &peer.public)
            .await
            .map_err(transport)?;
        let source = peer.public.ed25519_pub;
        let (mut cursor, mut hash) = self
            .account_blocking(move |node| Ok(node.forum_store.replica_cursor(&source)?))
            .await?;
        let request = [PROBE, &cursor.to_be_bytes(), &hash].concat();
        self.send_forum_replica_frame(&mut channel, revision, &request)
            .await?;
        for index in 0..PAGE {
            let mut bytes = channel.recv().await.map_err(transport)?;
            if index == 0 && cursor != 0 && bytes == b"reset" {
                cursor = 0;
                hash = [0; 32];
                bytes = channel.recv().await.map_err(transport)?;
            }
            if bytes == b"done" {
                return Ok(false);
            }
            let record: Record = bincode::options()
                .with_limit(MAX_HEADER)
                .deserialize(&bytes)
                .map_err(|_| invalid())?;
            if record.cursor <= cursor
                || record.sizes.len() > MAX_IMAGES
                || record
                    .sizes
                    .iter()
                    .any(|n| *n == 0 || *n as usize > MAX_IMAGE_BYTES)
            {
                return Err(invalid());
            }
            let mut images = Vec::new();
            for size in &record.sizes {
                let mut image = Vec::with_capacity(*size as usize);
                while image.len() < *size as usize {
                    let chunk = channel.recv().await.map_err(transport)?;
                    if chunk.len() != CHUNK.min(*size as usize - image.len()) {
                        return Err(invalid());
                    }
                    image.extend_from_slice(&chunk);
                }
                images.push(image);
            }
            // Carry the privacy admission lease into the actual database worker;
            // interrupting its awaiting task cannot release authority mid-commit.
            let privacy_lease = self.privacy.gate.clone().read_owned().await;
            if !channel.io_admitted() {
                return Err(invalid());
            }
            let remote = peer.public.clone();
            let proof = channel.peer_announcement().cloned();
            let next = record.cursor;
            let (changed, next_hash) = self
                .account_blocking(move |node| {
                    let _privacy_lease = privacy_lease;
                    let _commit = node
                        .account_sync_commit
                        .lock()
                        .expect("account sync commit");
                    if !node.forum_sibling_current(&remote, proof.as_ref(), revision) {
                        return Err(invalid());
                    }
                    let signer = record.operation.summary.certificate.device_ed25519_pub;
                    if signer != node.identity.public().ed25519_pub
                        && !node.linked_devices().iter().any(|dev| {
                            dev.public.ed25519_pub == signer
                                && node.account_private_sibling_current(&dev.public)
                        })
                    {
                        return Err(invalid());
                    }
                    Ok(node.forum_store.merge_replica(
                        &node.identity,
                        &record.operation,
                        record.body.as_deref(),
                        &images,
                        &source,
                        (next, hash),
                    )?)
                })
                .await?;
            if changed {
                self.note_ui_change();
                self.note_forum_catalog_change();
            }
            cursor = next;
            hash = next_hash;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::selection_tests::{sibling_nodes, sibling_peer};
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn forum_replica_converges_retains_conflicts_and_rejects_stale_resolution() {
        let (_dir, a, b) = sibling_nodes();
        for node in [&a, &b] {
            node.set_forum_host_guard(|| true);
        }
        let a_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let b_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to_a = sibling_peer(&b, &a, a_listener.local_addr().unwrap());
        let to_b = sibling_peer(&a, &b, b_listener.local_addr().unwrap());
        let a_server = tokio::spawn(a.clone().run_inbound_connections_for_test(a_listener));
        let b_server = tokio::spawn(b.clone().run_inbound_connections_for_test(b_listener));
        let id = [12; 16];
        a.nearby_write(Some(id), Some(0), Some("original")).unwrap();

        assert!(!b.pull_forum_replica(&to_a).await.unwrap());
        assert_eq!(
            b.forum_store.record(id).unwrap().unwrap().1.as_deref(),
            Some("original")
        );
        a.nearby_write(Some(id), Some(1), Some("first branch"))
            .unwrap();
        b.nearby_write(Some(id), Some(1), Some("second branch"))
            .unwrap();
        a.pull_forum_replica(&to_b).await.unwrap();
        b.pull_forum_replica(&to_a).await.unwrap();
        let heads: Vec<_> = a
            .nearby_conflicts(id)
            .unwrap()
            .into_iter()
            .map(|v| v.head)
            .collect();
        assert_eq!(heads.len(), 2);
        assert_eq!(
            b.nearby_conflicts(id)
                .unwrap()
                .into_iter()
                .map(|v| v.head)
                .collect::<Vec<_>>(),
            heads
        );
        assert!(
            a.nearby_write(Some(id), Some(2), Some("implicit winner"))
                .is_err()
        );
        assert!(a.nearby_resolve(id, heads[0..1].to_vec(), "stale").is_err());
        a.nearby_resolve(id, heads, "merged").unwrap();
        b.nearby_write(Some(id), Some(2), None).unwrap();
        b.pull_forum_replica(&to_a).await.unwrap();
        a.pull_forum_replica(&to_b).await.unwrap();
        for node in [&a, &b] {
            let (s, body) = node.forum_store.record(id).unwrap().unwrap();
            assert!(s.withdrawn && body.is_none());
            assert!(node.nearby_conflicts(id).unwrap().is_empty());
        }
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(16, 16)
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let image = jpeg.into_inner();
        let digest = hex::encode(Sha256::digest(&image));
        let body = format!(
            "{}{digest} {}\n\n![photo](mesh-image:{digest})",
            mesh_talk_protocol::forum::MARKDOWN_PREFIX,
            image.len()
        );
        let image_id = [32; 16];
        a.nearby_write_format(
            Some(image_id),
            Some(0),
            Some(&body),
            std::slice::from_ref(&image),
            true,
        )
        .unwrap();
        assert!(!b.pull_forum_replica(&to_a).await.unwrap());
        assert_eq!(b.forum_store.replica_images(&body).unwrap(), vec![image]);
        a.set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        assert!(b.pull_forum_replica(&to_a).await.is_err());
        a_server.abort();
        b_server.abort();
    }
}
