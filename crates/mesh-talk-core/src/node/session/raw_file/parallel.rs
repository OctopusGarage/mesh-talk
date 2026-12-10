//! One publisher of durable progress for all lanes of a verified attachment.
//! Lanes own disjoint signed digest pages and can revisit another lane's page
//! after it fails. Payload writes and range verification run outside the lock.

use super::*;
use crate::transport::plain_file::ReceiveFile;
use futures_util::{Stream, StreamExt, stream::FuturesUnordered};
use std::{collections::VecDeque, fs::File, sync::Mutex};
use tokio::{net::TcpStream, sync::Notify};

pub(in crate::node) struct RangePeer<'a> {
    pub channel: SecureChannel<TcpStream>,
    pub offer: Vec<u8>,
    pub authorized: Box<dyn Fn() -> bool + Send + Sync + 'a>,
    available: Option<Vec<u8>>,
    requested: bool,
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
            requested: false,
        }
    }
}

struct Allocation {
    bitmap: Vec<u8>,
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
            let missing: Vec<_> = range
                .filter(|&index| {
                    if bitmap_get(&self.bitmap, index) {
                        return false;
                    }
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

struct FileWork<'a> {
    store: &'a dyn RawReceiveStore,
    manifest: &'a AnyManifest,
    target: &'a File,
    state: Mutex<Allocation>,
    wake: Notify,
    progress: &'a (dyn Fn() + Send + Sync),
}

impl FileWork<'_> {
    async fn claim(&self, available: Option<&[u8]>) -> PageTurn {
        loop {
            let notified = self.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let turn = self
                .state
                .lock()
                .expect("range allocation lock")
                .claim(available);
            match turn {
                PageTurn::Waiting => notified.await,
                other => return other,
            }
        }
    }

    fn complete(&self) -> bool {
        let state = self.state.lock().expect("range allocation lock");
        (0..state.total).all(|index| bitmap_get(&state.bitmap, index))
    }

    fn checkpoint(&self, verified: &[u32]) -> io::Result<()> {
        let mut state = self.state.lock().expect("range allocation lock");
        for &index in verified {
            bitmap_set(&mut state.bitmap, index);
        }
        if let Err(error) = self
            .store
            .save_bitmap(self.manifest.file_conv(), &state.bitmap)
        {
            for &index in verified {
                bitmap_unset(&mut state.bitmap, index);
            }
            return Err(error);
        }
        drop(state);
        (self.progress)();
        Ok(())
    }

    fn release(&self, first: u32) {
        let mut state = self.state.lock().expect("range allocation lock");
        state.active -= 1;
        if (first..(first + PAGE_CHUNKS).min(state.total))
            .any(|index| !bitmap_get(&state.bitmap, index))
        {
            state.pending.push_back(first);
        }
        self.wake.notify_waiters();
    }
}

pub(in crate::node) async fn receive_from_sources<'a>(
    sources: impl Stream<Item = RangePeer<'a>> + Send,
    store: &dyn RawReceiveStore,
    manifest: AnyManifest,
    current: impl Fn() -> bool + Send + Sync,
    progress: impl Fn() + Send + Sync,
) -> Result<bool, SessionError> {
    let file = manifest.file_conv();
    let total = manifest.chunk_count();
    let author = manifest
        .range_author()
        .ok_or(SessionError::UnexpectedMessage)?;
    let chunk_size = manifest
        .chunk_size()
        .ok_or(SessionError::UnexpectedMessage)?;
    let sources = sources.filter_map(|mut peer| {
        let valid = (peer.authorized)()
            && match unpack(&peer.offer) {
                Ok(Frame::Offer {
                    file_conv,
                    total: offered,
                    chunk_size: size,
                    mode: TransferMode::PlainTcp,
                }) => file_conv == file && offered == total && size == chunk_size,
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
                    true
                }
                _ => false,
            };
        std::future::ready(valid.then_some(peer))
    });
    futures_util::pin_mut!(sources);
    let Some(mut first) = sources.next().await else {
        return Ok(false);
    };
    if !current() {
        return Ok(false);
    }
    if sources.size_hint().1 == Some(0) && first.available.is_none() {
        let result = receive_preluded(
            &mut first.channel,
            store,
            file,
            &first.offer,
            || current() && (first.authorized)(),
            progress,
        )
        .await?;
        return Ok(matches!(
            result,
            ReceiveOutcome::Complete { .. } | ReceiveOutcome::AlreadyComplete
        ));
    }
    if store.is_complete(file) {
        store.finalize(file).map_err(file_io)?;
        let _ = send_one(&mut first, Frame::AlreadyComplete).await;
        return Ok(true);
    }
    let prepared = (|| {
        let proof = ReceiveIndex::reserve(store, &manifest, author)?;
        let (target, bitmap) = open_reserved_receive(store, file, manifest.size())?;
        Ok::<_, io::Error>((proof, target, bitmap))
    })();
    let (proof, target, bitmap) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            if error.kind() == io::ErrorKind::StorageFull {
                let _ = send_one(&mut first, Frame::CapacityUnavailable).await;
            }
            return Err(file_io(error));
        }
    };
    let work = FileWork {
        manifest: &manifest,
        store,
        target: &target,
        state: Mutex::new(Allocation {
            bitmap,
            pending: (0..total).step_by(PAGE_CHUNKS as usize).collect(),
            active: 0,
            total,
        }),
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
                    if let Some(Some(peer)) = lane {
                        connected.push(peer);
                    }
                    // A complete bitmap makes further handshakes unnecessary.
                    if work.complete() {
                        accepting_sources = false;
                    }
                }
                source = sources.next(), if accepting_sources => {
                    match source {
                        Some(peer) => lanes.push(run_lane(peer, &work, author, &current)),
                        None => accepting_sources = false,
                    }
                }
            }
        }
    }
    let mut bitmap = work
        .state
        .into_inner()
        .expect("range allocation lock")
        .bitmap;
    if !current() || (0..total).any(|index| !bitmap_get(&bitmap, index)) {
        return Ok(false);
    }
    let mut inspector = ReceiveFile::new(manifest.size()).map_err(file_io)?;
    let file_hash = inspector.checksum(&target).await.map_err(file_io)?;
    if file_hash != manifest.checksum() {
        proof
            .retain_verified(&mut inspector, &target, &manifest, chunk_size, &mut bitmap)
            .await
            .map_err(file_io)?;
        store.save_bitmap(file, &bitmap).map_err(file_io)?;
        return Err(SessionError::UnexpectedMessage);
    }
    drop(inspector);
    drop(proof);
    drop(target);
    if !current() {
        return Ok(false);
    }
    store.finalize(file).map_err(file_io)?;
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
) -> Option<RangePeer<'a>> {
    let manifest = work.manifest;
    let mut receiver = ReceiveFile::new(manifest.size()).ok()?;
    let mut proof = ReceiveIndex::reserve(work.store, manifest, author).ok()?;
    let mut window = (INITIAL_REQUEST_CHUNKS * crate::file::CHUNK_SIZE)
        .div_ceil(manifest.chunk_size()? as usize);
    while current() && (peer.authorized)() {
        let PageTurn::Work { first, missing } = work.claim(peer.available.as_deref()).await else {
            return Some(peer);
        };
        let mut offset = 0;
        let result = async {
            while offset < missing.len() {
                let end = (offset + window).min(missing.len());
                let batch = &missing[offset..end];
                let started = tokio::time::Instant::now();
                if !current() || !(peer.authorized)() {
                    return Err(SessionError::UnexpectedMessage);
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
                        return Err(SessionError::UnexpectedMessage);
                    }
                    let mut frame = unpack(&read_control(&mut peer.channel).await?)?;
                    if let Frame::SignedIndex(page) = frame {
                        proof.accept(page, expected)?;
                        frame = unpack(&read_control(&mut peer.channel).await?)?;
                    }
                    let Frame::PlainChunk { index, hash } = frame else {
                        return Err(SessionError::UnexpectedMessage);
                    };
                    if expected != index
                        || proof.current.as_ref().and_then(|page| page.hash(index)) != Some(hash)
                    {
                        return Err(SessionError::UnexpectedMessage);
                    }
                    receive_plain_payload(
                        &mut peer.channel,
                        &mut receiver,
                        work.target,
                        manifest,
                        index,
                        hash,
                    )
                    .await?;
                }
                receiver.flush().map_err(file_io)?;
                work.target.sync_data().map_err(file_io)?;
                proof.checkpoint().map_err(file_io)?;
                work.checkpoint(batch).map_err(file_io)?;
                if batch.len() == window {
                    window =
                        crate::file::next_receive_window(window, REQUEST_CHUNKS, started.elapsed());
                }
                offset = end;
            }
            Ok::<_, SessionError>(())
        }
        .await;
        work.release(first);
        result.ok()?;
    }
    None
}

async fn send_one(peer: &mut RangePeer<'_>, frame: Frame) -> Result<(), SessionError> {
    tokio::time::timeout(CHUNK_IDLE, peer.channel.send(&packet(&frame)?))
        .await
        .map_err(timeout_error)??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::{FileKind, FileManifestV2, FileManifestV3, FileManifestV4, FileManifestV6};
    use crate::identity::device::DeviceIdentity;
    use crate::node::raw_receive_store::{NodeRawReceiveStore, NodeRawReceiveStoreWithManifest};
    use std::sync::Arc;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn surviving_native_sources_recover_another_lanes_page_and_publish_once() {
        let staging = tempfile::tempdir().unwrap();
        let received = tempfile::tempdir().unwrap();
        let file = ConversationId::new([7; 32]);
        let chunk_size = 4096;
        let chunk_count = PAGE_CHUNKS * 5 + 1;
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
        let body = staging.path().join("source.bin");
        let index = staging.path().join("source.index");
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
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_secs(10),
                receive_from_sources(sources, &store, manifest.clone(), || true, || {}),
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
