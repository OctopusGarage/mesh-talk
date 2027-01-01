//! Ephemeral reads. No event admission, download cursor, custody or delivery receipt.
use super::*;
use crate::file::AnyManifest;
use crate::identity::device::PublicIdentity;
use crate::node::files::{file_transfer_fingerprint, mime_from_name, static_preview_at};

pub(in crate::node) const THUMBNAIL: &[u8] = b"MT-THUMB-1";
const EDGE: u32 = 96;
const INPUT: usize = 32 * 1024 * 1024;
const RESPONSE: usize = 48 * 1024;
const RANGE: u64 = 256 * 1024;
const STEP: Duration = Duration::from_secs(2);

// Keep the partially read frame (or handshake) alive. All network steps
// in one range share the overrun allowance, including across providers.
async fn playback_step<T, E>(
    work: impl std::future::Future<Output = Result<T, E>>,
    spare: &mut Duration,
    progressing: impl FnOnce() -> bool,
) -> Result<T, ()> {
    use tokio::time::{Instant, timeout_at};
    let deadline = Instant::now() + STEP;
    tokio::pin!(work);
    match timeout_at(deadline, &mut work).await {
        Ok(result) => result.map_err(|_| ()),
        Err(_) if !spare.is_zero() && progressing() => {
            let result = timeout_at(deadline + *spare, work).await;
            *spare = spare.saturating_sub(deadline.elapsed());
            result.map_err(|_| ())?.map_err(|_| ())
        }
        Err(_) => Err(()),
    }
}

fn unavailable() -> NodeError {
    NodeError::Authorization("media preview unavailable".into())
}

fn eligible(m: &AnyManifest) -> bool {
    m.transfer_mode().is_encrypted()
        && m.protection().is_none()
        && m.snapshot_layout().is_none()
        && !m.uses_verified_ranges()
        && !crate::file::sticker::is_sticker_name(m.name())
        && m.chunk_size() == Some(crate::file::CHUNK_SIZE as u32)
        && m.size() > 0
}

fn thumbnail_request(m: &AnyManifest, offer: EventId) -> Option<Vec<u8>> {
    if !eligible(m)
        || m.size() > INPUT as u64
        || !matches!(
            mime_from_name(m.name()).as_str(),
            "image/jpeg" | "image/png"
        )
    {
        return None;
    }
    let mut request = THUMBNAIL.to_vec();
    request
        .extend(bincode::serialize(&(m.file_conv(), offer, file_transfer_fingerprint(m)?)).ok()?);
    Some(request)
}

impl Node {
    fn preview_offer(
        &self,
        file: ConversationId,
    ) -> Result<(AnyManifest, EventId, PublicIdentity), NodeError> {
        let manifest = self
            .active_attachment_manifest(file)?
            .filter(eligible)
            .ok_or_else(unavailable)?;
        let (_, _, offer, peer) = self
            .incoming_offer(file, None, None)?
            .ok_or_else(unavailable)?;
        if !self.attachment_chunk_author_allowed(file, &peer.ed25519_pub)? {
            return Err(unavailable());
        }
        let parent = self
            .log
            .lock()
            .expect("log lock")
            .event_conversation(&offer)?
            .ok_or_else(unavailable)?;
        if parent != super::super::conversation::dm_conversation_id(&self.identity.public(), &peer)
        {
            let channels = self.channels.lock().expect("channels lock");
            let state = channels.state(&parent).ok_or_else(unavailable)?;
            if state.is_dissolved()
                || !state.is_accepted_member(&self.user_id())
                || !state.is_accepted_member(&peer.user_id())
            {
                return Err(unavailable());
            }
        } else if !self.known_account_allowed(&peer) {
            return Err(unavailable());
        }
        self.check_attachment_recall(file, Some(offer))?;
        Ok((manifest, offer, peer))
    }

    pub(super) async fn thumbnail_response<S: crate::eventlog::sync::network::NetworkSyncStore>(
        self: &Arc<Self>,
        store: &std::sync::Mutex<S>,
        request: &[u8],
    ) -> Option<Vec<u8>> {
        static SLOT: Semaphore = Semaphore::const_new(1);
        let slot = SLOT.try_acquire().ok()?;
        let (file, offer, _): (ConversationId, EventId, [u8; 32]) =
            bincode::deserialize(request.strip_prefix(THUMBNAIL)?).ok()?;
        let author = Author::from_ed25519(self.identity.public().ed25519_pub);
        let current = || {
            let m = self.active_attachment_manifest(file).ok()??;
            if thumbnail_request(&m, offer)? != request
                || !self
                    .manifest_scopes(file)
                    .any(|s| s.is_ok_and(|s| s.author == author && s.event == offer))
            {
                return None;
            }
            Some(())
        };
        current()?;
        let node = self.clone();
        let permit = self.runtime_work.admit()?;
        let png = super::super::session::authorized_thumbnail(store, file, author, async move {
            permit
                .spawn_blocking(move || {
                    let _slot = slot;
                    let bytes = node.read_file(file).ok()?;
                    static_preview_at(&bytes, EDGE, INPUT).ok()
                })
                .await
                .ok()?
                .into_inner()
        })
        .await?;
        current()?;
        self.check_attachment_recall(file, Some(offer)).ok()?;
        if png.len() > RESPONSE {
            return None;
        }
        Some([request, png.as_slice()].concat())
    }

    /// One optional direct author exchange. Old peers simply close the session.
    pub async fn early_thumbnail(&self, file: ConversationId) -> Result<Vec<u8>, NodeError> {
        let (m, offer, peer) = self.preview_offer(file)?;
        let request = thumbnail_request(&m, offer).ok_or_else(unavailable)?;
        let route = self
            .routing_peers()
            .into_iter()
            .find(|r| r.public == peer && !r.post_office)
            .ok_or_else(unavailable)?;
        let mut channel = self
            .privacy_sync_dial(route.addr, &peer)
            .await
            .map_err(|_| unavailable())?;
        channel.send(&request).await.map_err(|_| unavailable())?;
        let reply = channel.recv().await.map_err(|_| unavailable())?;
        let png = reply
            .strip_prefix(request.as_slice())
            .filter(|p| p.len() <= RESPONSE && p.starts_with(b"\x89PNG\r\n\x1a\n"))
            .ok_or_else(unavailable)?;
        let dimensions = png.get(16..24).ok_or_else(unavailable)?;
        if !dimensions
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&n| (1..=EDGE).contains(&u32::from_be_bytes(n)))
        {
            return Err(unavailable());
        }
        let bytes = static_preview_at(png, EDGE, RESPONSE)?;
        let (latest, id, source) = self.preview_offer(file)?;
        if peer != source || thumbnail_request(&latest, id).as_ref() != Some(&request) {
            return Err(unavailable());
        }
        Ok(bytes)
    }

    /// The offer ID is the reader's authority for the lifetime of a playback.
    pub fn video_offer(&self, file: ConversationId) -> Result<(EventId, u64, String), NodeError> {
        let m = self
            .active_attachment_manifest(file)?
            .filter(eligible)
            .ok_or_else(unavailable)?;
        let local = if m.kind() == Some(crate::file::FileKind::Media) && self.media.contains(file) {
            let author = Author::from_ed25519(self.identity.public().ed25519_pub);
            let row = self
                .files
                .lock()
                .expect("files lock")
                .offers(Some(file), Some(author))
                .next()
                .transpose()?;
            row.filter(|row| {
                !self
                    .delivery
                    .lock()
                    .expect("delivery lock")
                    .manifest_event_erased(row.event)
            })
        } else {
            None
        };
        let offer = match local {
            Some(row) => {
                self.check_attachment_recall(file, Some(row.event))?;
                row.event
            }
            None => self.preview_offer(file)?.1,
        };
        let mime = mime_from_name(m.name());
        if !matches!(
            mime.as_str(),
            "video/mp4" | "video/webm" | "video/quicktime" | "video/x-m4v" | "video/ogg"
        ) {
            return Err(unavailable());
        }
        Ok((offer, m.size(), mime))
    }

    pub async fn video_range(
        &self,
        file: ConversationId,
        offer: EventId,
        start: u64,
        len: u64,
    ) -> Result<Vec<u8>, NodeError> {
        let binding = self.video_offer(file)?;
        let read = crate::node::content::ContentRead::new(offer, binding.1, start, len, RANGE)
            .ok_or_else(unavailable)?;
        if binding.0 != read.version {
            return Err(unavailable());
        }
        if self.media.contains(file) {
            let store = self.media.clone();
            let range = read.bytes.clone();
            let permit = self.runtime_work.admit().ok_or_else(unavailable)?;
            let read = permit
                .spawn_blocking(move || store.playback_range(file, binding.1, range))
                .await
                .map_err(|_| unavailable())?
                .into_inner();
            if self.video_offer(file)? != binding {
                return Err(unavailable());
            }
            if let Ok(bytes) = read {
                return Ok(bytes);
            }
        }
        let (m, id, peer) = self.preview_offer(file)?;
        if id != offer {
            return Err(unavailable());
        }
        if let Some(reader) = self.signed_downloads.export(file) {
            reader.note_range(tokio::time::Instant::now());
        }
        let author = Author::from_ed25519(peer.ed25519_pub);
        let stride = crate::file::CHUNK_SIZE as u64;
        let mut output = Vec::with_capacity(len as usize);
        let mut connection = None;
        let mut sources = None;
        let mut spare = STEP;
        let mut received = None;
        // One total overlap allowance per read, independent of chunk count.
        let overlap = tokio::time::Instant::now() + Duration::from_millis(50);
        for index in start / stride..=(read.bytes.end - 1) / stride {
            let idx = u32::try_from(index).map_err(|_| unavailable())?;
            let open = |e: &Event| {
                if e.conversation_id != file
                    || e.author != author
                    || e.seq != index + 1
                    || e.kind != EventKind::Message
                    || !e.verify_integrity()
                    || !e.verify_signature()
                {
                    return None;
                }
                crate::file::open_chunk_for(&m, idx, &e.ciphertext)
                    .ok()
                    .filter(|bytes| bytes.len() as u64 == stride.min(m.size() - index * stride))
            };
            let pending = self.signed_downloads.observe(file, author, idx);
            let local = || -> Result<_, NodeError> {
                let chunk = self
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .authored_file_chunk(&file, author, idx, 4 * 57 * 1024)?;
                Ok(chunk.as_ref().and_then(open))
            };
            let mut body = local()?;
            if body.is_none()
                && let Some(mut signal) = pending
            {
                let _ = tokio::time::timeout_at(overlap, signal.changed()).await;
                if self.video_offer(file)? != binding {
                    return Err(unavailable());
                }
                body = local()?;
            }
            if body.is_none()
                && let Some(export) = self.signed_downloads.export(file).filter(|e| e.ready())
            {
                let fingerprint = file_transfer_fingerprint(&m).ok_or_else(unavailable)?;
                let bytes = read.bytes.clone();
                let permit = self.runtime_work.admit().ok_or_else(unavailable)?;
                let local = permit
                    .spawn_blocking(move || export.read(fingerprint, binding.1, bytes))
                    .await
                    .map_err(|_| unavailable())?
                    .into_inner();
                if self.video_offer(file)? != binding {
                    return Err(unavailable());
                }
                if let Some(data) = local {
                    return Ok(data);
                }
            }
            while body.is_none() {
                if sources.is_none() {
                    sources = Some(crate::node::content::Sources::new(
                        self.file_recovery_sources(file, (start / RANGE) as usize, Some(&peer))?,
                    ));
                }
                let sources = sources.as_mut().unwrap();
                let route = sources.current().ok_or_else(unavailable)?;
                let source = &route.public;
                let progress = || {
                    if sources.standby().is_some() || self.signed_downloads.export(file).is_none() {
                        return None;
                    }
                    self.retained_attachment_progress(&m).ok().map(|p| p.done)
                };
                if !self.attachment_chunk_author_allowed(file, &peer.ed25519_pub)? {
                    return Err(unavailable());
                }
                let flight = self
                    .signed_downloads
                    .playback(file, offer, author, idx, source.ed25519_pub)
                    .ok_or_else(unavailable)?;
                let reply = flight
                    .get_or_init(|| async {
                        let seen = received.get_or_insert_with(progress);
                        let mut advancing = || {
                            let previous = *seen;
                            *seen = progress();
                            matches!((previous, *seen), (Some(before), Some(now)) if now > before)
                                && self.video_offer(file).is_ok_and(|active| active == binding)
                        };
                        if connection.is_none() {
                            let dial = playback_step(
                                self.privacy_sync_dial(route.addr, source),
                                &mut spare,
                                &mut advancing,
                            )
                            .await?;
                            connection = Some(dial);
                        }
                        if !self
                            .attachment_chunk_author_allowed(file, &peer.ed25519_pub)
                            .unwrap_or(false)
                        {
                            return Err(());
                        }
                        playback_step(
                            super::super::session::request_signed_chunk(
                                connection.as_mut().unwrap(),
                                file,
                                author,
                                idx,
                            ),
                            &mut spare,
                            advancing,
                        )
                        .await
                    })
                    .await;
                // Followers independently verify the signed chunk, decrypt it
                // and recheck the source. Only ciphertext crosses requests.
                body = reply.as_ref().ok().and_then(Option::as_ref).and_then(open);
                if body.is_none() {
                    connection = None;
                    if reply.is_err() {
                        sources.retire();
                    } else {
                        sources.reject_segment();
                    }
                } else {
                    if !self
                        .file_recovery_sources(file, (start / RANGE) as usize, Some(&peer))?
                        .iter()
                        .any(|r| r.public == *source)
                    {
                        return Err(unavailable());
                    }
                    sources.advanced_in_place();
                }
            }
            let bytes = body.unwrap();
            output.extend_from_slice(
                crate::node::content::window(&read.bytes, index * stride, &bytes)
                    .ok_or_else(unavailable)?,
            );
        }
        if self.video_offer(file)? != binding {
            return Err(unavailable());
        }
        // A signed chunk response is a complete sequential sync exchange.
        // Return only a clean channel after the last authorization check.
        // Timeouts, cancellation and rejected chunks drop it instead.
        if let Some(channel) = connection
            && self.signed_downloads.export(file).is_some()
        {
            self.recycle_sync_channel(channel);
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discovery::Announce,
        file::{CHUNK_SIZE, FileKind},
        identity::{account::Account, device::DeviceIdentity},
        node::test_support::node_with_files,
    };

    #[tokio::test(start_paused = true)]
    async fn playback_overrun_is_shared_and_requires_fresh_progress() {
        use tokio::time::{Instant, sleep};
        let mut spare = STEP;
        let never = std::future::pending::<Result<(), ()>>;
        let started = Instant::now();
        assert!(playback_step(never(), &mut spare, || false).await.is_err());
        assert_eq!(started.elapsed(), STEP);
        assert_eq!(spare, STEP);

        let late = async {
            sleep(STEP + Duration::from_millis(750)).await;
            Ok::<_, ()>(42)
        };
        assert_eq!(playback_step(late, &mut spare, || true).await, Ok(42));
        assert_eq!(spare, Duration::from_millis(1250));
        let started = Instant::now();
        assert!(playback_step(never(), &mut spare, || true).await.is_err());
        assert_eq!(started.elapsed(), STEP + Duration::from_millis(1250));
        assert!(spare.is_zero());
        let started = Instant::now();
        assert!(
            playback_step(never(), &mut spare, || panic!())
                .await
                .is_err()
        );
        assert_eq!(started.elapsed(), STEP);
    }

    #[tokio::test]
    async fn concurrent_cold_seeks_share_one_authenticated_chunk_and_refetch_after_release() {
        Box::pin(cold_seek(false)).await;
    }

    #[tokio::test]
    async fn progressing_download_keeps_slow_handshake_and_signed_reply_on_one_socket() {
        Box::pin(cold_seek(true)).await;
    }

    async fn cold_seek(slow: bool) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let aa = Account::generate();
        let bb = Account::generate();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ap =
            Announce::new_with_account(&alice, &aa, "Alice", listener.local_addr().unwrap().port());
        let bp = Announce::new_with_account(&bob, &bb, "Bob", 9);
        let (a, _, _) = node_with_files(source.path(), alice, aa, &bp);
        let (b, _, _) = node_with_files(target.path(), bob, bb, &ap);
        // The roster pins both accounts. Identity-only test handshakes
        // cannot be reused against a certified account announcement.
        for (node, path, own, peer) in
            [(&a, source.path(), &ap, &bp), (&b, target.path(), &bp, &ap)]
        {
            node.configure_privacy(
                path,
                "pw",
                own,
                Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
            )
            .unwrap();
            node.remember_peer(
                &peer.public(),
                Some(peer),
                listener.local_addr().unwrap().ip(),
            )
            .unwrap();
        }
        b.set_attachment_global_auto(false).unwrap();
        let path = source.path().join("seek.mp4");
        let bytes: Vec<u8> = (0..CHUNK_SIZE * 8).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let (id, file) = a
            .enqueue_file_to_account(&b.account_id(), &path, FileKind::File)
            .await
            .unwrap();
        let offer = a.delivery.lock().unwrap().message(id).unwrap().destinations[0]
            .event
            .clone();
        b.log.lock().unwrap().append_durable(offer.clone()).unwrap();
        b.process_file_events(offer.conversation_id);
        b.decide_attachment(file, true).unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let count = connections.clone();
        let server = tokio::spawn(async move {
            let mut jobs = tokio::task::JoinSet::new();
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let delayed = count.fetch_add(1, Ordering::Relaxed) > 0 && slow;
                let node = a.clone();
                jobs.spawn(async move {
                    if delayed {
                        tokio::time::sleep(Duration::from_millis(2100)).await;
                    }
                    if let Ok(channel) = node.privacy_accept(stream).await {
                        if delayed {
                            tokio::time::sleep(Duration::from_millis(2100)).await;
                        }
                        node.serve_connection(channel).await;
                    }
                });
                while jobs.try_join_next().is_some() {}
            }
        });
        let tail = bytes.len() as u64 - 128;
        if slow {
            use crate::eventlog::sync::network::NetworkSyncStore;
            let peer = ap.public();
            let author = Author::from_ed25519(peer.ed25519_pub);
            let mut channel = b.privacy_sync_dial(addr, &peer).await.unwrap();
            let store = b.sync_store(channel.peer_identity());
            let _reader = b.watch_video_export(file).unwrap();
            let (result, ()) = tokio::join!(biased;
                b.video_range(file, offer.id, tail, 128),
                async {
                    for index in 0..2 {
                        tokio::time::sleep(Duration::from_millis(if index == 0 { 200 } else { 2400 })).await;
                        let event = crate::node::session::request_signed_chunk(&mut channel, file, author, index)
                            .await.unwrap().unwrap();
                        store.lock().unwrap().ingest(event).unwrap();
                    }
                }
            );
            assert_eq!(result.unwrap(), bytes[bytes.len() - 128..]);
            assert_eq!(connections.load(Ordering::Relaxed), 2);
            assert_eq!(b.file_progress(file).unwrap().unwrap().done, 2);
            server.abort();
            let _ = server.await;
            return;
        }
        let (one, two) = tokio::join!(
            b.video_range(file, offer.id, tail, 128),
            b.video_range(file, offer.id, tail + 64, 16)
        );
        assert_eq!(one.unwrap(), bytes[bytes.len() - 128..]);
        assert_eq!(two.unwrap(), bytes[bytes.len() - 64..bytes.len() - 48]);
        assert_eq!(connections.load(Ordering::Relaxed), 1);
        let _reader = b.watch_video_export(file).unwrap();
        assert_eq!(
            b.video_range(file, offer.id, tail, 8).await.unwrap(),
            bytes[bytes.len() - 128..bytes.len() - 120]
        );
        assert_eq!(connections.load(Ordering::Relaxed), 2);
        // Sequential pages must fetch new signed data without another dial.
        for offset in [0, CHUNK_SIZE + 7, CHUNK_SIZE * 3] {
            assert_eq!(
                b.video_range(file, offer.id, offset as u64, 64)
                    .await
                    .unwrap(),
                bytes[offset..offset + 64]
            );
        }
        assert_eq!(connections.load(Ordering::Relaxed), 2);
        assert_eq!(b.file_progress(file).unwrap().unwrap().done, 0);
        b.decide_attachment(file, false).unwrap();
        assert!(b.video_range(file, offer.id, tail, 8).await.is_err());
        assert_eq!(connections.load(Ordering::Relaxed), 2);
        server.abort();
        let _ = server.await;
    }

    #[tokio::test]
    async fn playback_uses_committed_download_when_source_has_disconnected() {
        disconnected_playback(Withdrawal::AfterExport).await;
    }

    #[tokio::test]
    async fn recall_revokes_pending_and_retained_video_ranges() {
        disconnected_playback(Withdrawal::DuringRead).await;
    }

    #[tokio::test]
    async fn recall_stops_accepted_download_and_rejects_in_flight_chunks() {
        disconnected_playback(Withdrawal::DuringDownload).await;
    }

    enum Withdrawal {
        DuringDownload,
        DuringRead,
        AfterExport,
    }

    async fn disconnected_playback(withdrawal: Withdrawal) {
        use crate::eventlog::sync::network::NetworkSyncStore;
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let aa = Account::generate();
        let bb = Account::generate();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let ap = Announce::new_with_account(&alice, &aa, "Alice", addr.port());
        let bp = Announce::new_with_account(&bob, &bb, "Bob", 9);
        let (a, _, _) = node_with_files(source.path(), alice, aa, &bp);
        let (b, _, _) = node_with_files(target.path(), bob, bb, &ap);
        b.set_attachment_global_auto(true).unwrap();
        let path = source.path().join("clip.mp4");
        std::fs::write(&path, vec![42; CHUNK_SIZE * 3]).unwrap();
        let (id, file) = a
            .enqueue_file_to_account(&b.account_id(), &path, FileKind::File)
            .await
            .unwrap();
        let offer = a.delivery.lock().unwrap().message(id).unwrap().destinations[0]
            .event
            .clone();
        b.log.lock().unwrap().append_durable(offer.clone()).unwrap();
        b.process_file_events(offer.conversation_id);
        // History authenticates the author's account through this same
        // supplemental identity during normal account synchronization.
        b.import_file_message_identity(a.file_message_identity_bundle(id).unwrap().unwrap())
            .unwrap();
        assert!(
            b.account_history(&a.account_id(), 10)
                .unwrap()
                .iter()
                .any(|entry| entry.id == id && entry.file.is_some() && !entry.recalled)
        );
        let author = Author::from_ed25519(ap.public().ed25519_pub);
        let server = tokio::spawn(a.clone().run_accept_loop(listener));
        let mut channel = b.privacy_sync_dial(addr, &ap.public()).await.unwrap();
        let store = b.sync_store(channel.peer_identity());
        let event = crate::node::session::request_signed_chunk(&mut channel, file, author, 0)
            .await
            .unwrap()
            .unwrap();
        let second = crate::node::session::request_signed_chunk(&mut channel, file, author, 1)
            .await
            .unwrap()
            .unwrap();
        let last = crate::node::session::request_signed_chunk(&mut channel, file, author, 2)
            .await
            .unwrap()
            .unwrap();
        drop(channel);
        server.abort();
        let _ = server.await;
        let flight = b.signed_downloads.track(file, author, 0).unwrap();
        let (read, ()) = tokio::join!(biased;
            b.video_range(file,offer.id,3,16),
            async {store.lock().unwrap().ingest(event).unwrap();drop(flight);}
        );
        assert_eq!(read.unwrap(), [42; 16]);
        assert_eq!(b.file_progress(file).unwrap().unwrap().done, 1);
        if matches!(withdrawal, Withdrawal::DuringDownload) {
            b.decide_attachment(file, true).unwrap();
            assert!(
                b.attachment_chunk_author_allowed(file, author.ed25519_pub())
                    .unwrap()
            );
        }
        // Deliver the real signed control only after the reader is open.
        a.recall_account(&b.account_id(), id).await.unwrap();
        let control = a
            .log
            .lock()
            .unwrap()
            .events(&offer.conversation_id)
            .unwrap()
            .into_iter()
            .find(|event| event.kind == EventKind::Delete)
            .unwrap();
        let withdraw = || {
            b.log.lock().unwrap().append_durable(control).unwrap();
            b.project_private_dm_controls(offer.conversation_id)
                .unwrap();
            let history = b.account_history(&a.account_id(), 10).unwrap();
            assert!(history.iter().any(|entry| entry.id == id && entry.recalled));
        };
        if matches!(withdrawal, Withdrawal::DuringDownload) {
            let book = b.files.lock().unwrap().clone();
            assert!(!book.claim_downloads().unwrap().is_empty());
            withdraw();
            assert_eq!(b.attachment_consent_status(file).unwrap(), None);
            assert!(b.decide_attachment(file, true).is_err());
            // These genuine signed replies left the source before withdrawal.
            // Neither the batched pull nor a legacy single push may commit.
            assert!(matches!(
                store
                    .lock()
                    .unwrap()
                    .try_ingest_file_window(&[second.clone(), last]),
                Err(LogError::AdmissionRejected(_))
            ));
            assert!(matches!(
                store.lock().unwrap().ingest(second),
                Err(LogError::AdmissionRejected(_))
            ));
            b.pull_pending_files_direct().await;
            assert!(book.claim_downloads().unwrap().is_empty());
            b.set_attachment_global_auto(true).unwrap();
            b.pull_pending_files_direct().await;
            assert!(book.claim_downloads().unwrap().is_empty());
            assert_eq!(b.file_progress(file).unwrap().unwrap().done, 1);
            return;
        }
        if matches!(withdrawal, Withdrawal::DuringRead) {
            let flight = b.signed_downloads.track(file, author, 1).unwrap();
            let (pending, ()) = tokio::join!(biased;
                b.video_range(file, offer.id, CHUNK_SIZE as u64, 16),
                async {
                    store.lock().unwrap().ingest(second).unwrap();
                    store.lock().unwrap().ingest(last).unwrap();
                    withdraw();
                    drop(flight);
                }
            );
            assert!(pending.is_err(), "in-flight read survived recall");
            assert!(b.video_offer(file).is_err(), "new reader after recall");
            assert!(b.video_range(file, offer.id, 0, 4).await.is_err());
            assert!(b.read_file(file).is_err());
            let dest = target.path().join("withdrawn.mp4");
            assert!(b.save_file(file, &dest).is_err());
            assert!(!dest.exists());
            return;
        }
        let reader = b.watch_video_export(file).unwrap();
        store.lock().unwrap().ingest(second).unwrap();
        store.lock().unwrap().ingest(last).unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let saved = b
            .save_automatic_download_if("bob", file, downloads.path(), |commit| commit())
            .unwrap();
        assert_eq!(b.file_progress(file).unwrap().unwrap().done, 0);
        let offset = CHUNK_SIZE as u64 - 5;
        assert_eq!(
            b.video_range(file, offer.id, offset, 16).await.unwrap(),
            [42; 16]
        );
        let mut edited = vec![42; CHUNK_SIZE * 3];
        edited[CHUNK_SIZE + 20] = 33;
        std::fs::write(&saved, &edited).unwrap();
        assert!(b.video_range(file, offer.id, offset, 16).await.is_err());
        assert_eq!(b.video_range(file, offer.id, 0, 4).await.unwrap(), [42; 4]);
        withdraw();
        assert!(b.video_range(file, offer.id, 0, 4).await.is_err());
        assert!(b.video_offer(file).is_err());
        assert_eq!(std::fs::read(saved).unwrap(), edited);
        drop(reader);
        assert!(b.signed_downloads.export(file).is_none());
        assert!(b.video_range(file, offer.id, 0, 4).await.is_err());
    }

    #[tokio::test]
    async fn progressive_reads_are_ephemeral_bound_and_revocable() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let aa = Account::generate();
        let bob_account = Account::generate();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let ap = Announce::new_with_account(&alice, &aa, "Alice", address.port());
        let bp = Announce::new_with_account(&bob, &bob_account, "Bob", 9);
        let (a, _, _) = node_with_files(source.path(), alice, aa, &bp);
        let (b, _, _) = node_with_files(target.path(), bob, bob_account, &ap);
        let server = tokio::spawn(a.clone().run_accept_loop(listener));
        b.set_attachment_global_auto(false).unwrap();
        let bytes: Vec<_> = (0..CHUNK_SIZE * 4 + 37).map(|i| (i % 251) as u8).collect();
        for name in ["clip.mp4", "photo.png"] {
            let path = source.path().join(name);
            if name == "clip.mp4" {
                std::fs::write(&path, &bytes).unwrap();
            } else {
                image::DynamicImage::new_rgb8(384, 192).save(&path).unwrap();
            }
            let (id, file) = a
                .enqueue_file_to_account(&b.account_id(), &path, FileKind::File)
                .await
                .unwrap();
            let offer = a.delivery.lock().unwrap().message(id).unwrap().destinations[0]
                .event
                .clone();
            b.log.lock().unwrap().append_durable(offer.clone()).unwrap();
            b.process_file_events(offer.conversation_id);
            assert!(b.video_offer(file).is_err());
            assert!(b.early_thumbnail(file).await.is_err());
            b.decide_attachment(file, true).unwrap();
            if name == "clip.mp4" {
                let (event, size, _) = b.video_offer(file).unwrap();
                assert_eq!(size, bytes.len() as u64);
                assert!(b.video_range(file, event, size, 1).await.is_err());
                assert!(b.video_range(file, event, 0, RANGE + 1).await.is_err());
                assert!(
                    b.video_range(file, EventId::new([0; 32]), 0, 1)
                        .await
                        .is_err()
                );
                for (start, len) in [(size - 17, 17), (CHUNK_SIZE as u64 - 5, 245), (0, 20)] {
                    assert_eq!(
                        b.video_range(file, event, start, len).await.unwrap(),
                        bytes[start as usize..(start + len) as usize]
                    );
                }
            } else {
                let png = b.early_thumbnail(file).await.unwrap();
                let preview = image::load_from_memory(&png).unwrap();
                assert_eq!((preview.width(), preview.height()), (96, 48));
            }
            assert_eq!(b.file_progress(file).unwrap().unwrap().done, 0);
            assert!(!b.file_ready_to_save(file).unwrap());
            b.decide_attachment(file, false).unwrap();
            assert!(b.video_range(file, offer.id, 0, 1).await.is_err());
            assert!(b.early_thumbnail(file).await.is_err());
        }
        server.abort();
        let camera = source.path().join("camera.MOV");
        std::fs::write(&camera, &bytes).unwrap();
        let (_, local) = a
            .enqueue_file_to_account(&b.account_id(), &camera, FileKind::Media)
            .await
            .unwrap();
        std::fs::remove_file(camera).unwrap();
        let (event, size, _) = a.video_offer(local).unwrap();
        assert_eq!(size, bytes.len() as u64);
        assert_eq!(
            a.video_range(local, event, 65530, 37).await.unwrap(),
            bytes[65530..65567]
        );
        assert_eq!(
            a.video_range(local, event, size - 9, 9).await.unwrap(),
            bytes[bytes.len() - 9..]
        );
        assert!(a.video_range(local, event, size, 1).await.is_err());
    }
}
