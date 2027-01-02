//! Retained files use the original optional Favorites frames. Keep the SHA-256
//! header ahead of the body without staging plaintext or buffering a whole file.
use super::super::favorites::{FavoriteFile, MAX_FAVORITE_FILE_BYTES};
use super::*;
use std::io::{self, Read, Write};
use tokio::sync::mpsc;

const QUEUE: usize = 4;

fn initial_read_timeout(size: u64) -> Duration {
    let warmup = size.div_ceil(512 * 1024).min(120);
    READ_TIMEOUT + Duration::from_secs(warmup + size / (16 * 1024 * 1024))
}

fn unavailable() -> NodeError {
    NodeError::Authorization("favorite attachment unavailable".into())
}
fn file_error(error: io::Error) -> NodeError {
    NodeError::File(error.to_string())
}

#[derive(Clone)]
struct Selection {
    id: String,
    generation: u64,
    metadata: FavoriteFile,
    expires: Option<u64>,
    changes: tokio::sync::watch::Receiver<u64>,
    history_revision: u64,
}

impl Selection {
    fn still_authorized(
        &self,
        node: &Node,
        store: &super::super::favorites::FavoriteStore,
    ) -> bool {
        store.current.get(&self.id).is_some_and(|record| {
            !record.removed
                && record.generation == self.generation
                && record.favorite.messages.iter().any(|m| {
                    m.expires_at_ms == self.expires && m.file.as_ref() == Some(&self.metadata)
                })
                && !node.favorite_has_protected_content(&record.favorite)
                && self.expires.is_none_or(|end| end > node.expiry_now())
        })
    }

    fn refresh(&mut self, node: &Node) -> bool {
        if self.stale(node) {
            self.history_revision = node.account_history_revision();
            let store = node.favorites.lock().expect("favorites mutex");
            self.changes = store.subscribe_changes();
            return self.still_authorized(node, &store);
        }
        self.expires.is_none_or(|end| end > node.expiry_now())
    }

    fn stale(&self, node: &Node) -> bool {
        self.changes.has_changed().unwrap_or(true)
            || self.history_revision != node.account_history_revision()
    }
}

struct ChunkWriter<F>(F);
impl<F: FnMut(&[u8]) -> io::Result<()>> Write for ChunkWriter<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (self.0)(bytes)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct ChunkReader {
    chunks: mpsc::Receiver<Vec<u8>>,
    current: io::Cursor<Vec<u8>>,
}

impl Read for ChunkReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.current.position() == self.current.get_ref().len() as u64 {
            let Some(chunk) = self.chunks.blocking_recv() else {
                return Ok(0);
            };
            self.current = io::Cursor::new(chunk);
        }
        Read::read(&mut self.current, out)
    }
}

async fn receive_frame(
    channel: &mut SecureChannel<TcpStream>,
    timeout: Duration,
) -> Result<AccountHistoryFrame, NodeError> {
    let bytes = tokio::time::timeout(timeout, channel.recv())
        .await
        .map_err(|_| NodeError::Channel("favorite attachment timed out".into()))?
        .map_err(transport)?;
    match AccountHistoryFrame::decode_versioned(&bytes) {
        Some((AccountSyncVersion::V2, frame)) => Ok(frame),
        _ => Err(NodeError::Channel("invalid favorite attachment".into())),
    }
}

impl Node {
    fn favorite_transfer_allowed(&self, peer: &PublicIdentity, revision: u64) -> bool {
        let (policy, current) = self.device_sync_policy_snapshot();
        current == revision
            && policy.history
            && policy.attachments
            && !self
                .delivery_suspended
                .load(std::sync::atomic::Ordering::Acquire)
            && peer.ed25519_pub != self.identity.public().ed25519_pub
            && self.certified_sibling(peer)
    }

    fn select_favorite_transfer(&self, file: ConversationId) -> Result<Selection, NodeError> {
        let history_revision = self.account_history_revision();
        let store = self.favorites.lock().expect("favorites mutex");
        let id = hex::encode(file.as_bytes());
        let (id, generation, expected, expires) = store
            .current
            .values()
            .filter(|r| !r.removed)
            .find_map(|r| {
                let selected = r.favorite.messages.iter().find_map(|m| {
                    let f = m.file.as_ref()?;
                    (f.file_conv == id
                        && f.size <= MAX_FAVORITE_FILE_BYTES
                        && m.expires_at_ms.is_none_or(|end| end > self.expiry_now()))
                    .then(|| {
                        (
                            r.favorite.id.clone(),
                            r.generation,
                            f.clone(),
                            m.expires_at_ms,
                        )
                    })
                })?;
                (!self.favorite_has_protected_content(&r.favorite)).then_some(selected)
            })
            .ok_or_else(unavailable)?;
        Ok(Selection {
            id,
            generation,
            metadata: expected,
            expires,
            changes: store.subscribe_changes(),
            history_revision,
        })
    }

    pub(in crate::node) async fn serve_favorite_attachment(
        self: &Arc<Self>,
        channel: &mut SecureChannel<TcpStream>,
        account: &str,
        file: ConversationId,
    ) {
        let (_, revision) = self.device_sync_policy_snapshot();
        if account != self.account_id()
            || !channel.io_admitted()
            || !self.favorite_transfer_allowed(channel.peer_identity(), revision)
        {
            return;
        }
        let Some(_turn) = super::super::session::raw_file::FileTurn::try_acquire(
            &self.raw_send_claims,
            (file, channel.peer_identity().ed25519_pub),
            super::super::delivery_runtime::MAX_FILE_TRANSFERS,
        ) else {
            return;
        };
        let Ok(mut selection) = self
            .account_blocking(move |node| node.select_favorite_transfer(file))
            .await
        else {
            return;
        };
        let size = selection.metadata.size;
        let expires = selection.expires;

        let peer = channel.peer_identity().clone();
        let (tx, mut rx) = mpsc::channel(QUEUE);
        // Dropping the async half unblocks a full queue and cancels hashing
        // at the next media chunk. The blocking worker owns its runtime permit.
        let mut active = selection.clone();
        let produce = self.account_blocking(move |node| {
            // Retained copies already have an authenticated digest. Legacy
            // objects need one extra read before we can announce their hash.
            let mut checksum = node
                .favorite_media
                .expected_digest(file)
                .map_err(file_error)?;
            for sending in [false, true] {
                if !sending && checksum.is_some() {
                    continue;
                }
                if sending {
                    tx.blocking_send(AccountHistoryFrame::AttachmentStart {
                        file_conv: *file.as_bytes(),
                        name: "favorite.bin".into(),
                        size,
                        sha256: checksum.ok_or_else(unavailable)?,
                    })
                    .map_err(|_| unavailable())?;
                }
                let mut verifier = mesh_blob::BlobStreamVerifier::new(size);
                let mut sink = ChunkWriter(|bytes: &[u8]| {
                    if tx.is_closed()
                        || !node.favorite_transfer_allowed(&peer, revision)
                        || !active.refresh(&node)
                    {
                        return Err(io::Error::other("favorite transfer stopped"));
                    }
                    verifier
                        .push(bytes)
                        .map_err(|_| io::Error::other("oversized favorite attachment"))?;
                    if sending {
                        for chunk in bytes.chunks(MAX_CHUNK) {
                            tx.blocking_send(AccountHistoryFrame::AttachmentChunk {
                                bytes: chunk.to_vec(),
                            })
                            .map_err(|_| io::Error::other("favorite transfer stopped"))?;
                        }
                    }
                    Ok(())
                });
                node.favorite_media
                    .copy_decrypted(file, &mut sink)
                    .map_err(file_error)?;
                if !active.refresh(&node) {
                    return Err(unavailable());
                }
                if sending {
                    verifier
                        .finish(&checksum.ok_or_else(unavailable)?)
                        .map_err(|_| unavailable())?;
                } else {
                    checksum = Some(verifier.checksum().map_err(|_| unavailable())?);
                }
            }
            Ok(())
        });
        let _ = tokio::time::timeout(attachment_deadline(size), async {
            let transmit = async {
                // No input follows the request on this one-shot channel. Notice
                // a disconnect even while the first checksum pass is running.
                while let Some(frame) = tokio::select! {
                    frame = rx.recv() => frame,
                    _ = channel.watch_disconnect() => return Err(unavailable()),
                } {
                    // A metadata edit or a newly known canonical source requires a
                    // fresh protection check. Unrelated edits do not restart the file.
                    if selection.stale(self) {
                        let mut next = selection.clone();
                        selection = self
                            .account_blocking(move |node| {
                                next.refresh(&node).then_some(next).ok_or_else(unavailable)
                            })
                            .await?;
                    }
                    if expires.is_some_and(|end| end <= self.expiry_now())
                        || !self.certified_sibling(channel.peer_identity())
                        || !channel.io_admitted()
                    {
                        return Err(unavailable());
                    }
                    self.send_account_frame(channel, AccountSyncVersion::V2, revision, &frame)
                        .await?;
                }
                Ok(())
            };
            if tokio::try_join!(produce, transmit).is_ok()
                && !selection.stale(self)
                && expires.is_none_or(|end| end > self.expiry_now())
                && self.favorite_transfer_allowed(channel.peer_identity(), revision)
            {
                let _ = self
                    .send_account_frame(
                        channel,
                        AccountSyncVersion::V2,
                        revision,
                        &AccountHistoryFrame::AttachmentComplete,
                    )
                    .await;
            }
        })
        .await;
    }

    pub(super) async fn pull_favorite_attachment(
        self: &Arc<Self>,
        peer: &PeerRecord,
        file: ConversationId,
        revision: u64,
    ) -> Result<(), NodeError> {
        if peer.account_id.as_deref() != Some(self.account_id().as_str())
            || !self.favorite_transfer_allowed(&peer.public, revision)
        {
            return Err(unavailable());
        }
        let selection = self
            .account_blocking(move |node| {
                let selection = node.select_favorite_transfer(file)?;
                let media = &node.favorite_media;
                let size = selection.metadata.size;
                if !media.online() || media.budget().is_some_and(|limit| size > limit) {
                    return Err(NodeError::File(
                        "favorite storage unavailable or over budget".into(),
                    ));
                }
                let required = size + size.div_ceil(65536).max(1) * 16 + 24;
                if crate::storage::space::available_bytes(&media.root()).map_err(file_error)?
                    < required
                {
                    return Err(NodeError::File(
                        "insufficient space for favorite attachment".into(),
                    ));
                }
                Ok(selection)
            })
            .await?;
        let expected = &selection.metadata;
        let mut channel = self
            .privacy_dial(peer.addr, &peer.public)
            .await
            .map_err(transport)?;
        self.send_account_frame(
            &mut channel,
            AccountSyncVersion::V2,
            revision,
            &AccountHistoryFrame::FavoriteAttachmentRequest {
                version: 1,
                account_id: self.account_id(),
                file_conv: *file.as_bytes(),
            },
        )
        .await?;
        // A large source needs a local authenticated checksum pass before
        // sending the first frame. The worker still owns the whole deadline.
        // Allow slow initial reads without extending per-frame stalls or
        // adding an unbounded startup allowance on very large files.
        let initial = initial_read_timeout(expected.size);
        let AccountHistoryFrame::AttachmentStart {
            file_conv,
            size,
            sha256,
            ..
        } = receive_frame(&mut channel, initial).await?
        else {
            return Err(unavailable());
        };
        if file_conv != *file.as_bytes() || size != expected.size {
            return Err(unavailable());
        }
        let (tx, chunks) = mpsc::channel(QUEUE);
        let source = peer.public.clone();
        let name = expected.name.clone();
        let mut active = selection.clone();
        let (cancelled, cancel) = tokio::sync::oneshot::channel::<()>();
        let stage = self.account_blocking(move |node| {
            if node
                .favorite_media
                .expected_digest(file)
                .map_err(file_error)?
                .is_some_and(|digest| digest != sha256)
                || node
                    .active_attachment_manifest(file)?
                    .is_some_and(|manifest| {
                        manifest.original_size() != size || manifest.original_checksum() != sha256
                    })
            {
                return Err(NodeError::File(
                    "favorite attachment conflicts with original".into(),
                ));
            }
            let mut reader = ChunkReader {
                chunks,
                current: io::Cursor::default(),
            };
            node.favorite_media
                .prepare_from_reader_if(file, &name, &mut reader, size, || {
                    if !cancelled.is_closed()
                        && node.favorite_transfer_allowed(&source, revision)
                        && active.refresh(&node)
                    {
                        Ok(())
                    } else {
                        Err(io::Error::other("favorite transfer stopped"))
                    }
                })
                .and_then(|write| {
                    node.favorite_media
                        .reuse_ciphertext(write, sha256, size, || {
                            if cancelled.is_closed()
                                || !node.favorite_transfer_allowed(&source, revision)
                            {
                                return Err(io::Error::other("favorite transfer stopped"));
                            }
                            Ok(())
                        })
                })
                .map_err(file_error)
        });
        let receive = async {
            let mut verifier = mesh_blob::BlobStreamVerifier::new(size);
            loop {
                match receive_frame(&mut channel, READ_TIMEOUT).await? {
                    AccountHistoryFrame::AttachmentChunk { bytes } => {
                        verifier.push(&bytes).map_err(|_| {
                            NodeError::Channel("unexpected favorite attachment response".into())
                        })?;
                        tx.send(bytes).await.map_err(|_| unavailable())?;
                    }
                    AccountHistoryFrame::AttachmentComplete if verifier.remaining() == 0 => {
                        if verifier.finish(&sha256).is_err() {
                            return Err(NodeError::Channel(
                                "favorite attachment checksum mismatch".into(),
                            ));
                        }
                        return Ok(());
                    }
                    _ => {
                        return Err(NodeError::Channel(
                            "unexpected favorite attachment response".into(),
                        ));
                    }
                }
            }
        };
        let (prepared, ()) = tokio::try_join!(stage, receive)?;
        drop(cancel);
        let source = peer.public.clone();
        self.account_blocking(move |node| {
            let _commit = node.account_sync_commit.lock().expect("sync commit mutex");
            if !node.favorite_transfer_allowed(&source, revision) {
                return Err(unavailable());
            }
            let mut store = node.favorites.lock().expect("favorites mutex");
            if !selection.still_authorized(&node, &store) {
                return Err(unavailable());
            }
            node.publish_favorite_media(prepared, size)?;
            store.note_favorite_replica(file, source.user_id());
            drop(store);
            node.note_account_local_change();
            Ok(())
        })
        .await
    }
}

#[test]
fn favorite_first_frame_budget_rounds_warmup_and_counts_whole_blocks() {
    let mib = 1024 * 1024;
    for (size, seconds) in [
        (0, 0),
        (1, 1),
        (mib / 2, 1),
        (mib / 2 + 1, 2),
        (16 * mib - 1, 32),
        (16 * mib, 33),
        (64 * mib, 124),
    ] {
        assert_eq!(
            initial_read_timeout(size),
            READ_TIMEOUT + Duration::from_secs(seconds)
        );
    }
}
