//! One publisher of durable progress for all lanes of a verified attachment.
//! Lanes own disjoint signed digest pages and can revisit another lane's page
//! after it fails. Payload writes and range verification run outside the lock.

use super::*;
use crate::node::{raw_receive_store::RawReceiveTurn, runtime_work::WorkPermit};
use crate::transport::plain_file::{ReceiveFile, with_staged_file_io};
use futures_util::{Stream, StreamExt, stream::FuturesUnordered};
use std::{
    collections::VecDeque,
    fs::File,
    sync::{Arc, Mutex},
};
use tokio::{net::TcpStream, sync::Notify};

pub(in crate::node) struct RangePeer<'a> {
    pub channel: SecureChannel<TcpStream>,
    pub offer: Vec<u8>,
    pub authorized: Box<dyn Fn() -> bool + Send + Sync + 'a>,
    available: Option<Vec<u8>>,
    feedback: bool,
    requested: bool,
    advertised: u32,
    group_seed_page: usize,
}

impl<'a> RangePeer<'a> {
    pub(in crate::node) fn new(
        channel: SecureChannel<TcpStream>,
        offer: Vec<u8>,
        authorized: impl Fn() -> bool + Send + Sync + 'a,
    ) -> Self {
        Self {
            channel,
            offer,
            authorized: Box::new(authorized),
            available: None,
            feedback: false,
            requested: false,
            advertised: 0,
            group_seed_page: 0,
        }
    }

    pub(in crate::node) fn with_feedback(mut self, feedback: bool) -> Self {
        self.feedback = feedback;
        self
    }

    pub(in crate::node) fn with_group_seed_page(mut self, page: usize) -> Self {
        self.group_seed_page = page;
        self
    }
}

struct Allocation {
    bitmap: Vec<u8>,
    confirmed: u32,
    pending: VecDeque<u32>,
    active: usize,
    total: u32,
}

enum PageTurn {
    Work { first: u32, missing: Vec<u32> },
    Waiting,
    Done,
}

impl Allocation {
    fn pending_pages(total: u32, seed_page: usize) -> VecDeque<u32> {
        let mut pages: VecDeque<_> = (0..total).step_by(PAGE_CHUNKS as usize).collect();
        if !pages.is_empty() {
            let first = seed_page % pages.len();
            pages.rotate_left(first);
        }
        pages
    }

    fn claim(&mut self, available: Option<&[u8]>) -> PageTurn {
        for _ in 0..self.pending.len() {
            let first = self.pending.pop_front().expect("pending page");
            let range = first..(first + PAGE_CHUNKS).min(self.total);
            if available.is_some_and(|available| {
                let offset = (first / 8) as usize;
                let end = offset
                    .saturating_add(PAGE_CHUNKS as usize / 8)
                    .min(available.len());
                offset >= end || available[offset..end].iter().all(|&byte| byte == 0)
            }) {
                self.pending.push_back(first);
                continue;
            }
            let mut incomplete = false;
            let missing: Vec<_> = bitmap::missing(&self.bitmap, range)
                .filter(|&index| {
                    incomplete = true;
                    available.is_none_or(|available| bitmap_get(available, index))
                })
                .collect();
            if !missing.is_empty() {
                self.active += 1;
                return PageTurn::Work { first, missing };
            }
            if incomplete {
                self.pending.push_back(first);
            }
        }
        if self.active != 0 {
            PageTurn::Waiting
        } else {
            PageTurn::Done
        }
    }
}

struct ReceiveStorage {
    store: Box<dyn RawReceiveStore>,
    // The blocking write retains the claim and the runtime's profile access
    // even when the receiver's scheduling turn is aborted.
    _turn: RawReceiveTurn,
    _permit: WorkPermit,
}

impl ReceiveStorage {
    async fn run<T: Send + 'static>(
        self: &Arc<Self>,
        operation: impl FnOnce(&dyn RawReceiveStore) -> T + Send + 'static,
    ) -> io::Result<T> {
        let owned = self.clone();
        let (result, _storage) = tokio::task::spawn_blocking(move || {
            let storage = owned;
            let result = operation(storage.store.as_ref());
            // Drop returned handles and mappings before the last claim, even
            // when the result has no live async consumer.
            (result, storage)
        })
        .await
        .map_err(io::Error::other)?;
        Ok(result)
    }

    async fn sync<T: Send + 'static>(
        self: &Arc<Self>,
        operation: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        // The syscall can outlive the observation. A sync job owns no mapped
        // view and cannot write another payload, proof or bitmap.
        tokio::time::timeout(CHUNK_IDLE, self.run(move |_| operation()))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??
    }
}

struct FileWork<'a> {
    storage: &'a Arc<ReceiveStorage>,
    manifest: &'a AnyManifest,
    layout: BlobLayout,
    target: Arc<File>,
    state: Mutex<Allocation>,
    publication: tokio::sync::Mutex<()>,
    wake: Notify,
    progress: &'a (dyn Fn() + Send + Sync),
}

impl FileWork<'_> {
    async fn claim(
        &self,
        peer: &mut RangePeer<'_>,
        current: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<PageTurn, ReceiveFailure> {
        loop {
            let notified = self.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let (turn, confirmed) = {
                let mut state = self.state.lock().expect("range allocation lock");
                (state.claim(peer.available.as_deref()), state.confirmed)
            };
            match turn {
                PageTurn::Waiting => {
                    if !current() || !(peer.authorized)() {
                        return Err(ReceiveFailure::AuthorizationChanged);
                    }
                    advertise_checkpoint(peer, confirmed).await?;
                    notified.await;
                }
                other => return Ok(other),
            }
        }
    }

    fn complete(&self) -> bool {
        let state = self.state.lock().expect("range allocation lock");
        state.confirmed == state.total
    }

    async fn checkpoint(&self, verified: &[u32]) -> io::Result<u32> {
        let publication = self.publication.lock().await;
        let (mut bitmap, mut confirmed) = {
            let state = self.state.lock().expect("range allocation lock");
            (state.bitmap.clone(), state.confirmed)
        };
        for &index in verified {
            if bitmap_set(&mut bitmap, index) {
                confirmed += 1;
            }
        }
        let file = self.manifest.file_conv();
        let bitmap = self
            .storage
            .run(move |store| {
                store.save_bitmap(file, &bitmap)?;
                Ok::<_, io::Error>(bitmap)
            })
            .await??;
        {
            let mut state = self.state.lock().expect("range allocation lock");
            state.bitmap = bitmap;
            state.confirmed = confirmed;
        }
        drop(publication);
        self.wake.notify_waiters();
        (self.progress)();
        Ok(confirmed)
    }

    fn release(&self, first: u32) {
        let mut state = self.state.lock().expect("range allocation lock");
        state.active -= 1;
        if bitmap::missing(&state.bitmap, first..(first + PAGE_CHUNKS).min(state.total))
            .next()
            .is_some()
        {
            state.pending.push_back(first);
        }
        self.wake.notify_waiters();
    }
}

pub(in crate::node) async fn receive_from_sources<'a>(
    sources: impl Stream<Item = Result<RangePeer<'a>, NativePullFailure>> + Send,
    store: impl RawReceiveStore + 'static,
    turn: RawReceiveTurn,
    permit: WorkPermit,
    manifest: AnyManifest,
    current: impl Fn() -> bool + Send + Sync,
    progress: impl Fn() + Send + Sync,
) -> Result<bool, NativePullFailure> {
    let storage = Arc::new(ReceiveStorage {
        store: Box::new(store),
        _turn: turn,
        _permit: permit,
    });
    let store = storage.store.as_ref();
    let file = manifest.file_conv();
    let layout = transfer_layout(&manifest)?;
    let total = layout.chunk_count();
    let author = manifest
        .range_author()
        .ok_or(SessionError::UnexpectedMessage)?;
    let chunk_size = manifest
        .chunk_size()
        .ok_or(SessionError::UnexpectedMessage)?;
    let sources = sources.map(|peer| {
        let mut peer = peer?;
        if !(peer.authorized)() {
            return Err(NativePullFailure::AuthorizationChanged);
        }
        match unpack(&peer.offer) {
            Ok(Frame::Offer {
                file_conv,
                total: offered,
                chunk_size: size,
                mode: TransferMode::PlainTcp,
            }) if file_conv == file && offered == total && size == chunk_size => {}
            Ok(Frame::PartialOffer {
                file_conv,
                total: offered,
                chunk_size: size,
                available,
            }) if file_conv == file
                && offered == total
                && size == chunk_size
                && available.len() <= (total as usize).div_ceil(8)
                && available.iter().any(|&byte| byte != 0) =>
            {
                peer.available = Some(available);
            }
            _ => return Err(NativePullFailure::RouteInterrupted),
        }
        Ok(peer)
    });
    let mut sources = Box::pin(sources);
    let mut failure = None;
    let mut first = loop {
        match sources.next().await {
            Some(Ok(peer)) => break peer,
            Some(Err(error)) => failure = failure.max(Some(error)),
            None => return failure.map_or(Ok(false), Err),
        }
    };
    if !current() {
        return Err(NativePullFailure::AuthorizationChanged);
    }
    if sources.size_hint().1 == Some(0)
        && first.available.is_none()
        && !first.feedback
        && first.group_seed_page == 0
    {
        let result = receive_preluded_classified(
            &mut first.channel,
            store,
            file,
            &first.offer,
            || current() && (first.authorized)(),
            progress,
        )
        .await;
        return match result {
            Ok(ReceiveOutcome::Complete { .. } | ReceiveOutcome::AlreadyComplete) => Ok(true),
            Ok(ReceiveOutcome::Partial { .. }) => failure.map_or(Ok(false), Err),
            Err(error) => {
                let error = error.into();
                Err(failure.map_or(error, |prior| prior.max(error)))
            }
        };
    }
    if store.is_complete(file) {
        with_staged_file_io(|| store.finalize(file))?;
        let _ = send_one(&mut first, Frame::AlreadyComplete).await;
        return Ok(true);
    }
    let offered = manifest.clone();
    let prepared = storage
        .run(move |store| {
            let proof = ReceiveIndex::reserve(store, &offered, author)?;
            let (target, bitmap) = open_reserved_receive(store, file, offered.size())?;
            Ok::<_, io::Error>((proof, target, bitmap))
        })
        .await?;
    let (proof, target, bitmap) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            if error.kind() == io::ErrorKind::StorageFull {
                let _ = send_one(&mut first, Frame::CapacityUnavailable).await;
            }
            return Err(NativePullFailure::LocalStorage);
        }
    };
    let confirmed = bitmap::count(&bitmap, total);
    let work = FileWork {
        layout,
        manifest: &manifest,
        storage: &storage,
        target: Arc::new(target),
        state: Mutex::new(Allocation {
            bitmap,
            confirmed,
            pending: Allocation::pending_pages(total, first.group_seed_page),
            active: 0,
            total,
        }),
        publication: tokio::sync::Mutex::new(()),
        wake: Notify::new(),
        progress: &progress,
    };
    let mut connected = Vec::new();
    {
        let mut lanes = FuturesUnordered::new();
        lanes.push(run_lane(first, &work, author, &current));
        let mut accepting_sources = true;
        while accepting_sources || !lanes.is_empty() {
            tokio::select! {
                lane = lanes.next(), if !lanes.is_empty() => {
                    match lane {
                        Some(Ok(peer)) => connected.push(peer),
                        Some(Err(error)) => failure = failure.max(Some(error.into())),
                        None => {}
                    }
                    // A complete bitmap makes further handshakes unnecessary.
                    if work.complete() {
                        accepting_sources = false;
                    }
                }
                source = sources.next(), if accepting_sources => {
                    match source {
                        Some(Ok(peer)) => lanes.push(run_lane(peer, &work, author, &current)),
                        Some(Err(error)) => failure = failure.max(Some(error)),
                        None => accepting_sources = false,
                    }
                }
            }
        }
    }
    // Drop unfinished admission and handshake work before the local scan.
    drop(sources);
    let FileWork { target, state, .. } = work;
    let mut bitmap = state.into_inner().expect("range allocation lock").bitmap;
    if !current() {
        return Err(NativePullFailure::AuthorizationChanged);
    }
    if bitmap::count(&bitmap, total) != total {
        return failure.map_or(Ok(false), Err);
    }
    // A negotiated source knows the network phase has ended. Keep the final
    // receipt contingent on the whole-file hash and local publication.
    let validating = connected
        .iter_mut()
        .filter(|peer| peer.feedback && peer.requested && (peer.authorized)())
        .map(|peer| {
            send_one(
                peer,
                Frame::Checkpoint {
                    chunks: total,
                    verifying: true,
                },
            )
        });
    let _ = futures_util::future::join_all(validating).await;
    let mut inspector = ReceiveFile::new(manifest.size())?;
    let file_hash = verify_plain_file(&mut inspector, &target, &manifest).await?;
    if file_hash != manifest.checksum() {
        proof
            .retain_verified(&mut inspector, &target, layout, &mut bitmap)
            .await?;
        storage
            .run(move |store| store.save_bitmap(file, &bitmap))
            .await??;
        return Err(NativePullFailure::RouteInterrupted);
    }
    drop(inspector);
    drop(proof);
    drop(target);
    if !current() {
        return Err(NativePullFailure::AuthorizationChanged);
    }
    with_staged_file_io(|| store.finalize(file))?;
    progress();
    let _ = futures_util::future::join_all(connected.iter_mut().map(|peer| async move {
        if (peer.authorized)() {
            let frame = if peer.requested {
                Frame::Done { file_hash }
            } else {
                Frame::AlreadyComplete
            };
            let _ = send_one(peer, frame).await;
        }
    }))
    .await;
    Ok(true)
}

async fn run_lane<'a>(
    mut peer: RangePeer<'a>,
    work: &FileWork<'_>,
    author: [u8; 32],
    current: &(dyn Fn() -> bool + Send + Sync),
) -> Result<RangePeer<'a>, ReceiveFailure> {
    let manifest = work.manifest;
    let mut receiver = ReceiveFile::new(manifest.size())?;
    let offered = manifest.clone();
    let mut proof = work
        .storage
        .run(move |store| ReceiveIndex::reserve(store, &offered, author))
        .await??;
    let mut window = (INITIAL_REQUEST_CHUNKS * crate::file::CHUNK_SIZE).div_ceil(
        manifest
            .chunk_size()
            .ok_or(SessionError::UnexpectedMessage)? as usize,
    );
    while current() && (peer.authorized)() {
        let PageTurn::Work { first, missing } = work.claim(&mut peer, current).await? else {
            return Ok(peer);
        };
        let mut offset = 0;
        let result = async {
            while offset < missing.len() {
                let end = (offset + window).min(missing.len());
                let batch = &missing[offset..end];
                let started = tokio::time::Instant::now();
                if !current() || !(peer.authorized)() {
                    return Err(ReceiveFailure::AuthorizationChanged);
                }
                send_one(
                    &mut peer,
                    Frame::RequestRanges {
                        missing: batch.to_vec(),
                    },
                )
                .await?;
                peer.requested = true;
                for &expected in batch {
                    if !current() || !(peer.authorized)() {
                        return Err(ReceiveFailure::AuthorizationChanged);
                    }
                    let mut frame = unpack(&read_control(&mut peer.channel).await?)?;
                    if let Frame::SignedIndex(page) = frame {
                        proof = work
                            .storage
                            .run(move |_| {
                                proof.accept(page, expected)?;
                                Ok::<_, ReceiveFailure>(proof)
                            })
                            .await??;
                        frame = unpack(&read_control(&mut peer.channel).await?)?;
                    }
                    let Frame::PlainChunk { index, hash } = frame else {
                        return Err(SessionError::UnexpectedMessage.into());
                    };
                    if expected != index
                        || proof.current.as_ref().and_then(|page| page.hash(index)) != Some(hash)
                    {
                        return Err(SessionError::UnexpectedMessage.into());
                    }
                    receive_plain_payload(
                        &mut peer.channel,
                        &mut receiver,
                        &work.target,
                        work.layout,
                        index,
                        hash,
                    )
                    .await?;
                }
                #[cfg(not(target_os = "linux"))]
                {
                    receiver = work
                        .storage
                        .run(move |_| {
                            receiver.flush()?;
                            Ok::<_, io::Error>(receiver)
                        })
                        .await
                        .and_then(std::convert::identity)?;
                }
                let target = work.target.clone();
                work.storage.sync(move || target.sync_data()).await?;
                if proof.dirty {
                    proof = work
                        .storage
                        .sync(move || {
                            proof.checkpoint_blocking()?;
                            Ok(proof)
                        })
                        .await?;
                }
                let confirmed = work.checkpoint(batch).await?;
                if current() && (peer.authorized)() {
                    advertise_checkpoint(&mut peer, confirmed).await?;
                }
                if batch.len() == window {
                    window =
                        crate::file::next_receive_window(window, REQUEST_CHUNKS, started.elapsed());
                }
                offset = end;
            }
            Ok::<_, ReceiveFailure>((receiver, proof))
        }
        .await;
        work.release(first);
        (receiver, proof) = result?;
    }
    Err(ReceiveFailure::AuthorizationChanged)
}

async fn advertise_checkpoint(peer: &mut RangePeer<'_>, chunks: u32) -> Result<(), SessionError> {
    if peer.feedback && peer.requested && chunks > peer.advertised {
        send_one(
            peer,
            Frame::Checkpoint {
                chunks,
                verifying: false,
            },
        )
        .await?;
        peer.advertised = chunks;
    }
    Ok(())
}

async fn send_one(peer: &mut RangePeer<'_>, frame: Frame) -> Result<(), SessionError> {
    write_control(&mut peer.channel, &packet(&frame)?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_group_page_keeps_every_missing_page_reachable() {
        let total = 3 * PAGE_CHUNKS + 1;
        let pending = Allocation::pending_pages(total, 2);
        assert_eq!(
            pending,
            VecDeque::from([2 * PAGE_CHUNKS, 3 * PAGE_CHUNKS, 0, PAGE_CHUNKS])
        );
        let mut allocation = Allocation {
            bitmap: vec![0; (total as usize).div_ceil(8)],
            confirmed: 0,
            pending,
            active: 0,
            total,
        };
        let mut available = allocation.bitmap.clone();
        bitmap_set(&mut available, 0);
        let PageTurn::Work { first, missing } = allocation.claim(Some(&available)) else {
            panic!("an available fallback page must not wait for the preferred page");
        };
        assert_eq!((first, missing), (0, vec![0]));
        let PageTurn::Work { first, .. } = allocation.claim(None) else {
            panic!("a full source can still claim the preferred page");
        };
        assert_eq!(first, PAGE_CHUNKS);
        assert_eq!(
            allocation.pending,
            VecDeque::from([2 * PAGE_CHUNKS, 3 * PAGE_CHUNKS])
        );
    }
    use crate::file::{FileKind, FileManifestV2, FileManifestV3, FileManifestV4, FileManifestV6};
    use crate::identity::device::DeviceIdentity;
    use crate::node::raw_receive_store::{
        NodeRawReceiveStore, NodeRawReceiveStoreWithManifest, RawReceiveClaims,
    };
    use crate::node::runtime_work::RuntimeWork;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn plaintext_verification_can_finish_after_the_control_idle_deadline() {
        Box::pin(assert_plaintext_confirmation_after_idle(true, false)).await;
    }

    #[tokio::test]
    async fn legacy_plaintext_can_finish_after_the_control_idle_deadline() {
        Box::pin(assert_plaintext_confirmation_after_idle(false, false)).await;
    }

    #[tokio::test]
    async fn repeated_plaintext_range_does_not_extend_the_senders_deadline() {
        Box::pin(assert_plaintext_confirmation_after_idle(true, true)).await;
    }

    async fn assert_plaintext_confirmation_after_idle(feedback: bool, repeat_range: bool) {
        let source = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let bytes = [0x8a; 12_288];
        let file = ConversationId::new([15; 32]);
        let v2 = FileManifestV2 {
            name: "integrity.bin".into(),
            size: bytes.len() as u64,
            mime: "application/octet-stream".into(),
            checksum: chunk_hash(&bytes),
            file_key: [0; 32],
            file_nonce: [0; 8],
            file_conv: file,
            chunk_size: 4096,
            chunk_count: 3,
            chunk_hashes: Vec::new(),
        };
        let snapshot = source.path().join("snapshot");
        std::fs::write(&snapshot, bytes).unwrap();
        Binding::from_staged(&v2)
            .append_index(
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(&snapshot)
                    .unwrap(),
                &bytes
                    .as_chunks::<4096>()
                    .0
                    .iter()
                    .map(|chunk| chunk_hash(chunk))
                    .collect::<Vec<_>>(),
                &identity,
            )
            .unwrap();
        let manifest = crate::file::decode_manifest(
            &FileManifestV6 {
                inner: FileManifestV4 {
                    v3: FileManifestV3 {
                        v2,
                        kind: FileKind::File,
                        image_dimensions: None,
                    },
                }
                .encode(),
                mode: TransferMode::PlainTcp,
            }
            .encode_verified_ranges(&identity.public().ed25519_pub),
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let expected = identity.public();
        let (progress_tx, mut progress_rx) = tokio::sync::mpsc::unbounded_channel();
        // On Windows the peer can receive bytes before TransmitFile completes.
        // The channel holds a read permit until the native send returns. Take
        // and release the write permit before advancing beyond its 10s timeout.
        let send_gate = Arc::new(tokio::sync::RwLock::new(()));
        let sender = tokio::spawn({
            let gate = send_gate.clone();
            let manifest = manifest.clone();
            async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut channel = SecureChannel::accept(stream, &identity).await.unwrap();
                channel.set_io_admission(gate, Arc::new(|| true));
                let request = channel.recv().await.unwrap();
                assert_eq!(fetch_conversation(&request), Some((file, feedback)));
                let source = Source {
                    #[cfg(not(windows))]
                    file: File::open(snapshot).unwrap(),
                    #[cfg(windows)]
                    path: snapshot,
                    revoked: std::sync::atomic::AtomicBool::new(false),
                };
                send_from_file(
                    &mut channel,
                    &manifest,
                    &source,
                    feedback,
                    || true,
                    |confirmed| {
                        progress_tx.send(confirmed).unwrap();
                    },
                )
                .await
            }
        });
        let mut channel = SecureChannel::connect(stream, &recipient, Some(&expected))
            .await
            .unwrap();
        let _ = request_fetch(&mut channel, file, feedback).await.unwrap();
        channel
            .send(&packet(&Frame::RequestRanges { missing: vec![0] }).unwrap())
            .await
            .unwrap();
        assert!(matches!(
            unpack(&channel.recv().await.unwrap()),
            Ok(Frame::SignedIndex(_))
        ));
        let target = tempfile::tempfile().unwrap();
        target.set_len(bytes.len() as u64).unwrap();
        let mut receive = ReceiveFile::new(bytes.len() as u64).unwrap();
        for index in 0..3u32 {
            let expected_hash =
                chunk_hash(&bytes[index as usize * 4096..(index as usize + 1) * 4096]);
            assert!(
                matches!(unpack(&channel.recv().await.unwrap()), Ok(Frame::PlainChunk { index: actual, hash }) if actual == index && hash == expected_hash)
            );
            receive_plain_payload(
                &mut channel,
                &mut receive,
                &target,
                transfer_layout(&manifest).unwrap(),
                index,
                expected_hash,
            )
            .await
            .unwrap();
            if index == 0 {
                if feedback {
                    sync_staged_data(&target).await.unwrap();
                    channel
                        .send(
                            &packet(&Frame::Checkpoint {
                                chunks: 1,
                                verifying: false,
                            })
                            .unwrap(),
                        )
                        .await
                        .unwrap();
                    assert_eq!(progress_rx.recv().await.unwrap(), 1);
                }
                drop(send_gate.write().await);
                tokio::time::pause();
                tokio::time::advance(CHUNK_IDLE - Duration::from_secs(1)).await;
                tokio::time::resume();
                if repeat_range {
                    channel
                        .send(&packet(&Frame::RequestRanges { missing: vec![0] }).unwrap())
                        .await
                        .unwrap();
                    assert!(matches!(
                        unpack(&channel.recv().await.unwrap()),
                        Ok(Frame::PlainChunk { index: 0, .. })
                    ));
                    receive_plain_payload(
                        &mut channel,
                        &mut receive,
                        &target,
                        transfer_layout(&manifest).unwrap(),
                        0,
                        expected_hash,
                    )
                    .await
                    .unwrap();
                    drop(send_gate.write().await);
                    tokio::time::pause();
                    tokio::time::advance(CHUNK_IDLE + Duration::from_secs(3)).await;
                    tokio::time::resume();
                    let error = tokio::time::timeout(Duration::from_secs(1), sender)
                        .await
                        .expect("replay must not renew the original wait")
                        .unwrap()
                        .unwrap_err();
                    assert!(
                        matches!(&error, SessionError::Transport(crate::transport::TransportError::Io(error))
                            if error.kind() == io::ErrorKind::TimedOut),
                        "expected a sender timeout, got {error:?}"
                    );
                    return;
                }
                channel
                    .send(
                        &packet(&Frame::RequestRanges {
                            missing: vec![1, 2],
                        })
                        .unwrap(),
                    )
                    .await
                    .unwrap();
            }
        }
        if feedback {
            channel
                .send(
                    &packet(&Frame::Checkpoint {
                        chunks: 3,
                        verifying: true,
                    })
                    .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(progress_rx.recv().await.unwrap(), 2);
        }
        drop(send_gate.write().await);
        tokio::time::pause();
        // Combined with the earlier delay, completing now exceeds the old
        // whole-exchange allowance for this three-chunk file.
        tokio::time::advance(CHUNK_IDLE + Duration::from_secs(4)).await;
        tokio::time::resume();
        assert!(
            !sender.is_finished(),
            "the validating receiver still owns the final reply"
        );
        channel
            .send(
                &packet(&Frame::Done {
                    file_hash: chunk_hash(&bytes),
                })
                .unwrap(),
            )
            .await
            .unwrap();
        assert!(sender.await.unwrap().unwrap());
    }

    struct HeldBitmapStore {
        inner: NodeRawReceiveStoreWithManifest<'static>,
        first_checkpoint: Mutex<
            Option<(
                tokio::sync::oneshot::Sender<()>,
                std::sync::mpsc::Receiver<()>,
            )>,
        >,
    }

    impl RawReceiveStore for HeldBitmapStore {
        fn target_path(&self, file: ConversationId) -> io::Result<std::path::PathBuf> {
            self.inner.target_path(file)
        }

        fn bitmap(&self, file: ConversationId) -> Option<Vec<u8>> {
            self.inner.bitmap(file)
        }

        fn save_bitmap(&self, file: ConversationId, bitmap: &[u8]) -> io::Result<()> {
            if !bitmap.is_empty()
                && let Some((entered, release)) = self.first_checkpoint.lock().unwrap().take()
            {
                entered.send(()).unwrap();
                release
                    .recv_timeout(Duration::from_secs(3))
                    .expect("second same-file source must start a range before bitmap I/O resumes");
            }
            for (position, byte) in self
                .bitmap(file)
                .unwrap_or_default()
                .into_iter()
                .enumerate()
            {
                assert_eq!(byte & bitmap.get(position).copied().unwrap_or(0), byte);
            }
            self.inner.save_bitmap(file, bitmap)
        }

        fn open_range_index(&self, file: ConversationId) -> io::Result<File> {
            self.inner.open_range_index(file)
        }

        fn manifest(&self, file: ConversationId) -> Option<AnyManifest> {
            self.inner.manifest(file)
        }

        fn is_complete(&self, file: ConversationId) -> bool {
            self.inner.is_complete(file)
        }

        fn finalize(&self, file: ConversationId) -> io::Result<()> {
            self.inner.finalize(file)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn slow_bitmap_io_does_not_stop_another_lane_of_the_same_file() {
        let staging = tempfile::tempdir().unwrap();
        let received = tempfile::tempdir().unwrap();
        let (manifest, bytes) = parallel_source(staging.path(), PAGE_CHUNKS + 1);
        let file = manifest.file_conv();
        let recipient = DeviceIdentity::generate();
        let mut lanes = VecDeque::new();
        let mut servers = tokio::task::JoinSet::new();
        let (entered, checkpoint_started) = tokio::sync::oneshot::channel();
        let (release, wait_for_other_lane) = std::sync::mpsc::channel();
        for range in [0..PAGE_CHUNKS, PAGE_CHUNKS..PAGE_CHUNKS + 1] {
            let first = range.start;
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let source = DeviceIdentity::generate();
            let public = source.public();
            let body = File::open(staging.path().join("source.bin")).unwrap();
            let index = File::open(staging.path().join("source.index")).unwrap();
            let offered = manifest.clone();
            let release = release.clone();
            servers.spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut channel = SecureChannel::accept(stream, &source).await.unwrap();
                let mut available = Vec::new();
                for chunk in range {
                    bitmap_set(&mut available, chunk);
                }
                if first == PAGE_CHUNKS {
                    channel.set_test_frame_observer(Arc::new(move |sent, frame| {
                        if !sent
                            && matches!(unpack(frame), Ok(Frame::RequestRanges { missing }) if missing == [PAGE_CHUNKS])
                        {
                            let _ = release.send(());
                        }
                    }));
                }
                assert!(
                    send_partial_replica(&mut channel, &offered, &body, &index, &available, || true)
                        .await
                        .unwrap()
                );
            });
            let stream = TcpStream::connect(address).await.unwrap();
            let mut channel = SecureChannel::connect(stream, &recipient, Some(&public))
                .await
                .unwrap();
            let offer = read_fetch_offer(&mut channel, file).await.unwrap();
            lanes.push_back(RangePeer::new(channel, offer, || true));
        }
        let first = lanes.pop_front().unwrap();
        let second = lanes.pop_front().unwrap();
        let sources = futures_util::stream::once(std::future::ready(first)).chain(
            futures_util::stream::once(async move {
                checkpoint_started.await.unwrap();
                second
            }),
        );
        let store = HeldBitmapStore {
            inner: NodeRawReceiveStoreWithManifest::in_directory(received.path(), manifest.clone()),
            first_checkpoint: Mutex::new(Some((entered, wait_for_other_lane))),
        };
        let claims = RawReceiveClaims::default();
        let claim = store.inner.claim(&claims).unwrap();
        let permit = Arc::new(RuntimeWork::default()).admit().unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_secs(10),
                receive_from_sources(
                    sources.map(Ok),
                    store,
                    claim,
                    permit,
                    manifest.clone(),
                    || true,
                    || {}
                ),
            )
            .await
            .unwrap()
            .unwrap()
        );
        while let Some(result) = servers.join_next().await {
            result.unwrap();
        }
        let (body, _) = NodeRawReceiveStore::open_replica_in(received.path(), &manifest).unwrap();
        let mut published = Vec::new();
        std::io::Read::read_to_end(&mut &body, &mut published).unwrap();
        assert_eq!(published, bytes);
    }

    #[tokio::test]
    async fn cancelled_disk_job_holds_receive_claim_and_runtime_until_it_retires() {
        let staging = tempfile::tempdir().unwrap();
        let received = tempfile::tempdir().unwrap();
        let (manifest, _) = parallel_source(staging.path(), 1);
        let file = manifest.file_conv();
        let store =
            NodeRawReceiveStoreWithManifest::in_directory(received.path(), manifest.clone());
        let probe = NodeRawReceiveStoreWithManifest::in_directory(received.path(), manifest);
        let claims = RawReceiveClaims::default();
        let runtime = Arc::new(RuntimeWork::default());
        let storage = Arc::new(ReceiveStorage {
            _turn: store.claim(&claims).unwrap(),
            _permit: runtime.admit().unwrap(),
            store: Box::new(store),
        });
        let (entered, checkpoint_started) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        let caller = tokio::spawn(async move {
            storage
                .run(move |store| {
                    entered.send(()).unwrap();
                    held.recv_timeout(Duration::from_secs(3)).unwrap();
                    store.save_bitmap(file, &[1]).unwrap();
                })
                .await
        });
        checkpoint_started.await.unwrap();
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        assert!(probe.claim(&claims).is_none());
        assert_eq!(probe.bitmap(file), None);
        runtime.close();
        let retired = claims.wait_until_released(file);
        let drained = runtime.drain();
        tokio::pin!(retired, drained);
        assert!(futures_util::poll!(&mut retired).is_pending());
        assert!(futures_util::poll!(&mut drained).is_pending());
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(retired, drained);
        })
        .await
        .unwrap();
        assert_eq!(probe.bitmap(file), Some(vec![1]));
        assert!(probe.claim(&claims).is_some());
    }

    #[test]
    fn parallel_layout_rejects_ambiguous_counts_before_opening_a_lane() {
        let staging = tempfile::tempdir().unwrap();
        let (mut manifest, _) = parallel_source(staging.path(), 2);
        let layout = transfer_layout(&manifest).unwrap();
        assert_eq!(chunk_range(layout, 1).unwrap(), (4096, 4096 - 17));
        assert!(chunk_range(layout, 2).is_err());
        let AnyManifest::V6 { inner, .. } = &mut manifest else {
            panic!("expected range manifest")
        };
        let AnyManifest::V4(card) = inner.as_mut() else {
            panic!("expected compact layout")
        };
        card.v3.v2.chunk_count = 3;
        assert!(transfer_layout(&manifest).is_err());
    }

    fn parallel_source(staging: &std::path::Path, chunk_count: u32) -> (AnyManifest, Vec<u8>) {
        let file = ConversationId::new([7; 32]);
        let chunk_size = 4096;
        let bytes: Vec<u8> = (0..chunk_count * chunk_size - 17)
            .map(|offset| (offset.wrapping_mul(67) ^ offset.rotate_left(13)) as u8)
            .collect();
        let author = DeviceIdentity::generate();
        let v2 = FileManifestV2 {
            name: "parallel.bin".into(),
            size: bytes.len() as u64,
            mime: "application/octet-stream".into(),
            checksum: chunk_hash(&bytes),
            file_key: [0; 32],
            file_nonce: [0; 8],
            file_conv: file,
            chunk_size,
            chunk_count,
            chunk_hashes: Vec::new(),
        };
        let body = staging.join("source.bin");
        let index = staging.join("source.index");
        std::fs::write(&body, &bytes).unwrap();
        Binding::from_staged(&v2)
            .append_index(
                File::create(&index).unwrap(),
                &bytes
                    .chunks(chunk_size as usize)
                    .map(chunk_hash)
                    .collect::<Vec<_>>(),
                &author,
            )
            .unwrap();
        let manifest = crate::file::decode_manifest(
            &FileManifestV6 {
                inner: FileManifestV4 {
                    v3: FileManifestV3 {
                        v2,
                        kind: FileKind::File,
                        image_dimensions: None,
                    },
                }
                .encode(),
                mode: TransferMode::PlainTcp,
            }
            .encode_verified_ranges(&author.public().ed25519_pub),
        )
        .unwrap();
        (manifest, bytes)
    }

    #[tokio::test]
    async fn failed_native_bitmap_checkpoint_preserves_pending_work_and_recovers() {
        let staging = tempfile::tempdir().unwrap();
        let received = tempfile::tempdir().unwrap();
        let (manifest, bytes) = parallel_source(staging.path(), 1);
        let file = manifest.file_conv();
        let claims = RawReceiveClaims::default();
        let runtime = Arc::new(RuntimeWork::default());
        let recipient = DeviceIdentity::generate();

        for fail_checkpoint in [true, false] {
            let store =
                NodeRawReceiveStoreWithManifest::in_directory(received.path(), manifest.clone());
            let target = store.target_path(file).unwrap();
            let blocker = target.with_extension("bitmap.tmp");
            if fail_checkpoint {
                // Bypass the initial empty-bitmap write so the fault is
                // exercised after receiving and verifying the first batch.
                ReceiveFile::resize(&File::create(&target).unwrap(), manifest.size()).unwrap();
                std::fs::create_dir(&blocker).unwrap();
            }
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let source = DeviceIdentity::generate();
            let public = source.public();
            let body = File::open(staging.path().join("source.bin")).unwrap();
            let index = File::open(staging.path().join("source.index")).unwrap();
            let offered = manifest.clone();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut channel = SecureChannel::accept(stream, &source).await.unwrap();
                send_partial_replica(&mut channel, &offered, &body, &index, &[1], || true).await
            });
            let stream = TcpStream::connect(address).await.unwrap();
            let mut channel = SecureChannel::connect(stream, &recipient, Some(&public))
                .await
                .unwrap();
            let offer = read_fetch_offer(&mut channel, file).await.unwrap();
            let claim = store.claim(&claims).unwrap();
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                receive_from_sources(
                    futures_util::stream::iter([Ok(RangePeer::new(channel, offer, || true))]),
                    store,
                    claim,
                    runtime.admit().unwrap(),
                    manifest.clone(),
                    || true,
                    || {},
                ),
            )
            .await
            .unwrap();
            let served = tokio::time::timeout(Duration::from_secs(5), server)
                .await
                .unwrap()
                .unwrap();

            if fail_checkpoint {
                assert_eq!(result, Err(NativePullFailure::LocalStorage));
                let probe = NodeRawReceiveStoreWithManifest::in_directory(
                    received.path(),
                    manifest.clone(),
                );
                assert_eq!(std::fs::read(target).unwrap(), bytes);
                assert_eq!(probe.bitmap(file), None);
                assert!(!probe.is_complete(file));
                assert!(!matches!(served, Ok(true)));
                std::fs::remove_dir(blocker).unwrap();
            } else {
                assert!(result.unwrap());
                assert!(served.unwrap());
            }
        }
        let (body, _) = NodeRawReceiveStore::open_replica_in(received.path(), &manifest).unwrap();
        let mut published = Vec::new();
        std::io::Read::read_to_end(&mut &body, &mut published).unwrap();
        assert_eq!(published, bytes);
    }

    #[tokio::test]
    async fn native_pull_distinguishes_interrupted_route_and_lost_authorization() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let staging = tempfile::tempdir().unwrap();
        let received = tempfile::tempdir().unwrap();
        let (manifest, _) = parallel_source(staging.path(), 1);
        let file = manifest.file_conv();
        let chunk_size = manifest.chunk_size().unwrap();
        let claims = RawReceiveClaims::default();
        let runtime = Arc::new(RuntimeWork::default());
        let recipient = DeviceIdentity::generate();
        let store =
            || NodeRawReceiveStoreWithManifest::in_directory(received.path(), manifest.clone());

        for revoke in [false, true] {
            let authorized = Arc::new(AtomicBool::new(true));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let source = DeviceIdentity::generate();
            let public = source.public();
            let server_authorized = Arc::clone(&authorized);
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut channel = SecureChannel::accept(stream, &source).await.unwrap();
                write_control(
                    &mut channel,
                    &packet(&Frame::Offer {
                        file_conv: file,
                        total: 1,
                        chunk_size,
                        mode: TransferMode::PlainTcp,
                    })
                    .unwrap(),
                )
                .await
                .unwrap();
                assert!(matches!(
                    unpack(&read_control(&mut channel).await.unwrap()),
                    Ok(Frame::RequestRanges { missing }) if missing == [0]
                ));
                if revoke {
                    server_authorized.store(false, Ordering::Release);
                }
            });
            let stream = TcpStream::connect(address).await.unwrap();
            let mut channel = SecureChannel::connect(stream, &recipient, Some(&public))
                .await
                .unwrap();
            let offer = read_fetch_offer(&mut channel, file).await.unwrap();
            let claim = store().claim(&claims).unwrap();
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                receive_from_sources(
                    futures_util::stream::iter([Ok(
                        RangePeer::new(channel, offer, || true).with_feedback(true)
                    )]),
                    store(),
                    claim,
                    runtime.admit().unwrap(),
                    manifest.clone(),
                    || authorized.load(Ordering::Acquire),
                    || panic!("no checkpoint without a verified payload"),
                ),
            )
            .await
            .unwrap();
            server.await.unwrap();
            assert_eq!(
                result,
                Err(if revoke {
                    NativePullFailure::AuthorizationChanged
                } else {
                    NativePullFailure::RouteInterrupted
                })
            );
            // Opening a new part durably initializes an empty bitmap.
            assert_eq!(store().bitmap(file), Some(Vec::new()));
            assert!(!store().is_complete(file));
        }
    }

    #[tokio::test]
    async fn relay_prefix_is_durable_bounded_and_never_confirms_the_full_body() {
        let source = tempfile::tempdir().unwrap();
        let relay = tempfile::tempdir().unwrap();
        let (manifest, bytes) = parallel_source(source.path(), 7);
        let file = manifest.file_conv();
        let prefix = 3 * u64::from(manifest.chunk_size().unwrap());
        for expected in [3, 0] {
            let sender = DeviceIdentity::generate();
            let public = sender.public();
            let receiver = DeviceIdentity::generate();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let body = File::open(source.path().join("source.bin")).unwrap();
            let index = File::open(source.path().join("source.index")).unwrap();
            let tx = async {
                let mut channel =
                    SecureChannel::accept(listener.accept().await.unwrap().0, &sender)
                        .await
                        .unwrap();
                send_from_replica(&mut channel, &manifest, &body, &index, || true)
                    .await
                    .unwrap()
            };
            let rx = async {
                let store =
                    NodeRawReceiveStoreWithManifest::in_directory(relay.path(), manifest.clone())
                        .with_body_limit(prefix);
                let mut channel = SecureChannel::connect(
                    TcpStream::connect(addr).await.unwrap(),
                    &receiver,
                    Some(&public),
                )
                .await
                .unwrap();
                let offer = channel.recv().await.unwrap();
                receive_preluded(&mut channel, &store, file, &offer, || true, || {})
                    .await
                    .unwrap()
            };
            let (complete, result) = tokio::join!(tx, rx);
            assert!(!complete);
            assert!(matches!(result,ReceiveOutcome::Partial{received} if received==expected));
            assert!(NodeRawReceiveStore::open_replica_in(relay.path(), &manifest).is_err());
            let part = NodeRawReceiveStore::open_partial_in(relay.path(), &manifest).unwrap();
            assert_eq!(part.available, vec![7]);
            let mut saved = Vec::new();
            std::io::Read::read_to_end(&mut &part.body, &mut saved).unwrap();
            assert_eq!(saved, bytes[..prefix as usize]);
        }
    }

    #[tokio::test]
    async fn surviving_native_sources_recover_another_lanes_page_and_publish_once() {
        let staging = tempfile::tempdir().unwrap();
        let received = tempfile::tempdir().unwrap();
        let chunk_count = PAGE_CHUNKS * 5 + 1;
        let (manifest, bytes) = parallel_source(staging.path(), chunk_count);
        let file = manifest.file_conv();
        let chunk_size = manifest.chunk_size().unwrap();
        let body = staging.path().join("source.bin");
        let index = staging.path().join("source.index");
        let recipient = Arc::new(DeviceIdentity::generate());
        let mut lanes = Vec::new();
        let mut servers = tokio::task::JoinSet::new();
        let (first_request, additional_sources) = tokio::sync::oneshot::channel();
        let mut first_request = Some(first_request);
        for lane in 0..3 {
            let first_request = first_request.take();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let carrier = DeviceIdentity::generate();
            let public = carrier.public();
            let body = body.clone();
            let index = index.clone();
            let manifest = manifest.clone();
            servers.spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut channel = SecureChannel::accept(stream, &carrier).await.unwrap();
                if lane == 0 {
                    channel.send(&packet(&Frame::Offer {
                        file_conv: file, total: chunk_count, chunk_size, mode: TransferMode::PlainTcp,
                    }).unwrap()).await.unwrap();
                    let first = channel.recv().await.unwrap();
                    assert!(matches!(unpack(&first), Ok(Frame::RequestRanges { missing }) if missing.first() == Some(&0)));
                    first_request.unwrap().send(()).unwrap();
                    return (lane, 0);
                }
                let body = File::open(body).unwrap();
                let index = File::open(index).unwrap();
                let mut available = Vec::new();
                for chunk in (0..chunk_count).filter(|chunk| chunk % 2 == lane - 1) {
                    bitmap_set(&mut available, chunk);
                }
                assert!(send_partial_replica(&mut channel, &manifest, &body, &index, &available, || true).await.unwrap());
                (lane, channel.sent_frame_bytes())
            });
            let stream = TcpStream::connect(address).await.unwrap();
            let mut channel = SecureChannel::connect(stream, &recipient, Some(&public))
                .await
                .unwrap();
            let offer = read_fetch_offer(&mut channel, file).await.unwrap();
            lanes.push(RangePeer::new(channel, offer, || true));
        }
        let store =
            NodeRawReceiveStoreWithManifest::in_directory(received.path(), manifest.clone());
        let remaining = lanes.split_off(1);
        let sources = futures_util::stream::iter(lanes).chain(
            futures_util::stream::once(async move {
                additional_sources
                    .await
                    .expect("first source must start before its alternatives");
                futures_util::stream::iter(remaining)
            })
            .flatten(),
        );
        let claims = RawReceiveClaims::default();
        let claim = store.claim(&claims).unwrap();
        let permit = Arc::new(RuntimeWork::default()).admit().unwrap();
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_secs(10),
                receive_from_sources(
                    sources.map(Ok),
                    store,
                    claim,
                    permit,
                    manifest.clone(),
                    || true,
                    || {}
                ),
            )
            .await
            .unwrap()
            .unwrap()
        );
        let mut sources = 0;
        while let Some(result) = servers.join_next().await {
            let (lane, control_bytes) = result.unwrap();
            if lane != 0 {
                // Each surviving source supplied a signed page, which is
                // separate from its offer and from the bytes of another source.
                assert!(control_bytes > 8 * 1024);
                sources += 1;
            }
        }
        assert_eq!(sources, 2);
        let (body, _) = NodeRawReceiveStore::open_replica_in(received.path(), &manifest).unwrap();
        let mut published = Vec::new();
        std::io::Read::read_to_end(&mut &body, &mut published).unwrap();
        assert_eq!(published, bytes);
    }
}
