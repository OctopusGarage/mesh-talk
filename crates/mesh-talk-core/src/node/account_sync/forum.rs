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
    pub(in crate::node) fn forum_sibling_current(
        &self,
        peer: &PublicIdentity,
        proof: Option<&Announce>,
        revision: u64,
    ) -> bool {
        let (policy, current) = self.device_sync_policy_snapshot();
        policy.history
            && current == revision
            && self.feature_enabled(crate::node::OptionalFeature::Forum)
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
                use crate::node::content::{ReadError, receive_frames};
                let image =
                    receive_frames(&mut channel, *size as usize, MAX_IMAGE_BYTES, CHUNK, || {
                        true
                    })
                    .await
                    .map_err(|error| match error {
                        ReadError::Transport(error) => transport(error),
                        ReadError::Framing => invalid(),
                    })?;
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

    async fn discussion_siblings() -> (
        tempfile::TempDir,
        Arc<Node>,
        Arc<Node>,
        TcpListener,
        TcpListener,
        PeerRecord,
    ) {
        use crate::discovery::DiscoveryVisibility;
        let (root, a, b) = sibling_nodes();
        let a_socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let b_socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to_a = sibling_peer(&b, &a, a_socket.local_addr().unwrap());
        sibling_peer(&a, &b, b_socket.local_addr().unwrap());
        for (n, addr, dir) in [
            (&a, a_socket.local_addr().unwrap(), "source"),
            (&b, b_socket.local_addr().unwrap(), "receiver"),
        ] {
            let proof = Announce::new_with_account(&n.identity, &n.account, "source", addr.port());
            n.configure_privacy(
                &root.path().join(dir),
                "pw",
                &proof,
                Arc::new(DiscoveryVisibility::with_inventory(true, || {
                    vec![crate::discovery::scope::LanInterface {
                        address: std::net::Ipv4Addr::LOCALHOST.into(),
                        prefix: 8,
                        index: Some(1),
                    }]
                })),
            )
            .unwrap();
            n.set_forum_host_guard(|| true);
        }
        (root, a, b, a_socket, b_socket, to_a)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn selective_history_requires_its_own_grant_and_never_copies_device_choices() {
        use crate::node::{DiscussionIntent, discussion::Audience};
        let (_root, a, b, a_socket, _b_socket, to_a) = discussion_siblings().await;
        let server = tokio::spawn(a.clone().run_inbound_connections_for_test(a_socket));
        a.nearby_set_sharing_if(true, |f| f()).await.unwrap();
        let api = a.discussion_session().unwrap();
        let post = api
            .publish_selective([29; 16], "new", &[], false, Audience::Lan)
            .unwrap();
        let grant = api.selective_snapshot(post).unwrap().unwrap().grant;
        api.set_selective_choices(&grant, true, true).unwrap();
        let api = a.discussion_session().unwrap();
        let id = api
            .write_selective(
                &grant,
                [1; 16],
                &DiscussionIntent::Comment {
                    reply_to: None,
                    text: "private history".into(),
                },
            )
            .unwrap();
        b.pull_forum_replica(&to_a).await.unwrap();
        let reader = b.discussion_session().unwrap();
        assert!(
            reader
                .pull_selective_history(&a.user_id(), post)
                .await
                .is_err()
        );
        reader.join_selective(&grant).unwrap();
        assert!(reader.pull_history(&a.user_id(), post).await.is_err());
        assert!(
            !reader
                .pull_selective_history(&a.user_id(), post)
                .await
                .unwrap()
        );
        assert!(
            reader
                .selective_item(&grant, id)
                .unwrap()
                .evidence
                .deletion()
                .is_none()
        );
        let view = reader.selective_snapshot(post).unwrap().unwrap();
        assert!(!view.participate && !view.advertise);
        let page = reader.selective_comment_page(&grant, None).unwrap();
        assert_eq!(page.comments.len(), 1);
        assert_eq!(page.comments[0].text.as_deref(), Some("private history"));
        assert!(reader.selective_exports(&grant).unwrap().is_empty());
        api.write_selective(&grant, [2; 16], &DiscussionIntent::Delete { target: id })
            .unwrap();
        a.set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        assert!(
            reader
                .pull_selective_history(&a.user_id(), post)
                .await
                .is_err()
        );
        a.set_device_sync_category(SyncCategory::History, true)
            .unwrap();
        assert!(
            !reader
                .pull_selective_history(&a.user_id(), post)
                .await
                .unwrap()
        );
        assert!(
            reader
                .selective_item(&grant, id)
                .unwrap()
                .evidence
                .deletion()
                .is_some()
        );
        server.abort();
        let _ = server.await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn discussion_history_is_scoped_to_active_siblings_and_local_consent() {
        use crate::node::{
            DiscussionChoices, DiscussionIntent,
            discussion::{Audience, Policy},
        };
        let (_root, a, b, a_socket, _b_socket, to_a) = discussion_siblings().await;
        let server = tokio::spawn(a.clone().run_inbound_connections_for_test(a_socket));
        a.nearby_set_sharing_if(true, |f| f()).await.unwrap();
        let api = a.discussion_session().unwrap();
        let post = api
            .publish(
                [8; 16],
                "discussion",
                &[],
                false,
                Policy {
                    audience: Audience::Lan,
                    comments: true,
                },
            )
            .unwrap();
        api.set_choices(
            post,
            DiscussionChoices {
                participate: true,
                advertise: true,
                carry: true,
            },
        )
        .unwrap();
        let api = a.discussion_session().unwrap();
        let first = api
            .write(
                post,
                [1; 16],
                &DiscussionIntent::Vote {
                    liked: true,
                    reviewed: vec![],
                },
            )
            .unwrap();
        b.pull_forum_replica(&to_a).await.unwrap();
        let reader = b.discussion_session().unwrap();
        reader.join(&a.user_id(), post).await.unwrap();
        assert!(!reader.pull_history(&a.user_id(), post).await.unwrap());
        let snapshot = reader.snapshot(post).unwrap().unwrap();
        assert_eq!(snapshot.choices, DiscussionChoices::default());
        assert_eq!((snapshot.known_likes, snapshot.my_heads), (1, vec![first]));
        api.write(
            post,
            [2; 16],
            &DiscussionIntent::Vote {
                liked: false,
                reviewed: vec![first],
            },
        )
        .unwrap();
        a.set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        assert!(reader.pull_history(&a.user_id(), post).await.is_err());
        a.set_device_sync_category(SyncCategory::History, true)
            .unwrap();
        a.nearby_set_sharing_if(false, |f| f()).await.unwrap();
        assert!(reader.pull_history(&a.user_id(), post).await.is_err());
        assert_eq!(reader.snapshot(post).unwrap().unwrap().known_likes, 1);
        a.nearby_set_sharing_if(true, |f| f()).await.unwrap();
        assert!(!reader.pull_history(&a.user_id(), post).await.unwrap());
        assert_eq!(reader.snapshot(post).unwrap().unwrap().known_likes, 0);
        server.abort();
        let _ = server.await;
    }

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
        assert!(
            a.nearby_resolve_with_images(id, heads.clone(), &body, true, &[vec![0]])
                .is_err()
        );
        assert_eq!(a.nearby_conflicts(id).unwrap().len(), 2);
        a.nearby_resolve_with_images(id, heads, &body, true, std::slice::from_ref(&image))
            .unwrap();
        assert_eq!(
            a.forum_store.replica_images(&body).unwrap(),
            std::slice::from_ref(&image)
        );
        b.nearby_write(Some(id), Some(2), None).unwrap();
        b.pull_forum_replica(&to_a).await.unwrap();
        a.pull_forum_replica(&to_b).await.unwrap();
        for node in [&a, &b] {
            let (s, body) = node.forum_store.record(id).unwrap().unwrap();
            assert!(s.withdrawn && body.is_none());
            assert!(node.nearby_conflicts(id).unwrap().is_empty());
        }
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn forum_host_serves_synced_original_after_publisher_disconnects_and_stops_when_disabled()
    {
        use crate::discovery::{Announce, DiscoveryVisibility};
        use crate::identity::{account::Account, device::DeviceIdentity};
        use crate::node::test_support::node_with_files;
        use std::net::Ipv4Addr;
        let (root, source, host) = sibling_nodes();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to_source = sibling_peer(&host, &source, listener.local_addr().unwrap());
        sibling_peer(&source, &host, host_listener.local_addr().unwrap());
        source.set_forum_host_guard(|| true);
        host.set_forum_host_guard(|| true);
        let server = tokio::spawn(source.clone().run_inbound_connections_for_test(listener));
        let id = [54; 16];
        source
            .nearby_write(Some(id), Some(0), Some("hosted"))
            .unwrap();
        host.pull_forum_replica(&to_source).await.unwrap();
        server.abort();
        let _ = server.await;
        drop(source);
        let reader_key = DeviceIdentity::generate();
        let reader_account = Account::generate();
        let host_proof = Announce::new_with_account(
            &host.identity,
            &host.account,
            "host",
            host_listener.local_addr().unwrap().port(),
        );
        let reader_proof =
            Announce::new_with_account(&reader_key, &reader_account, "reader", 45123);
        let reader_dir = root.path().join("reader");
        let (reader, _, _) = node_with_files(&reader_dir, reader_key, reader_account, &host_proof);
        reader.set_forum_host_guard(|| true);
        sibling_peer(&host, &reader, "127.0.0.1:45123".parse().unwrap());
        for (node, proof, dir) in [
            (&host, &host_proof, root.path().join("receiver")),
            (&reader, &reader_proof, reader_dir),
        ] {
            node.configure_privacy(
                &dir,
                "pw",
                proof,
                Arc::new(DiscoveryVisibility::with_inventory(true, || {
                    vec![crate::discovery::scope::LanInterface {
                        address: Ipv4Addr::LOCALHOST.into(),
                        prefix: 8,
                        index: Some(1),
                    }]
                })),
            )
            .unwrap();
        }
        let serving = tokio::spawn(host.clone().run_inbound_connections_for_test(host_listener));
        let device = host.user_id();
        assert!(!host.nearby_sharing().unwrap());
        host.nearby_set_sharing_if(true, |f| f()).await.unwrap();
        reader.refresh_forum_peer(&device).await.unwrap();
        assert!(reader.nearby_page(0).unwrap().0.is_empty());
        host.nearby_set_hosting_if(true, |f| f()).await.unwrap();
        reader.refresh_forum_peer(&device).await.unwrap();
        reader.fetch_forum_body(&device, id).await.unwrap();
        assert_eq!(
            reader
                .nearby_cached_entry(&device, id)
                .unwrap()
                .unwrap()
                .body,
            "hosted"
        );
        host.nearby_set_hosting_if(false, |f| f()).await.unwrap();
        assert!(host.nearby_sharing().unwrap());
        assert!(reader.fetch_forum_body(&device, id).await.is_err());
        reader.nearby_clear_cache().unwrap();
        reader.refresh_forum_peer(&device).await.unwrap();
        assert!(reader.nearby_page(0).unwrap().0.is_empty());
        serving.abort();
    }
}
