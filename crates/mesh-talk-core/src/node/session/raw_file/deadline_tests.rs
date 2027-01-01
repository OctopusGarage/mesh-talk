use super::*;
use crate::file::{FileKind, FileManifestV2, FileManifestV3, FileManifestV4, FileManifestV6};
use crate::identity::device::DeviceIdentity;
use crate::transport::plain_file::ReceiveFile;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const RANGE_BYTES: u32 = 256 * 1024;
const LARGE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const SMALL_BYTES: u64 = 4 * RANGE_BYTES as u64;

struct Exchange {
    sent_bytes: Arc<AtomicU64>,
    channel: SecureChannel<TcpStream>,
    manifest: AnyManifest,
    confirmed: mpsc::UnboundedReceiver<u32>,
    sender: JoinHandle<Result<bool, SessionError>>,
    cached_page: Option<u32>,
}

impl Exchange {
    async fn start(size: u64, feedback: bool) -> Self {
        let author = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let file_conv = ConversationId::new([96; 32]);
        let count = (size / u64::from(RANGE_BYTES)) as u32;
        let range_hash = chunk_hash(&vec![0; RANGE_BYTES as usize]);
        let v2 = FileManifestV2 {
            name: "deadline.bin".into(),
            size,
            mime: "application/octet-stream".into(),
            checksum: [29; 32],
            file_key: [0; 32],
            file_nonce: [0; 8],
            file_conv,
            chunk_size: RANGE_BYTES,
            chunk_count: count,
            chunk_hashes: Vec::new(),
        };
        // Only the requested ranges need a payload in this deadline fixture.
        // Keep the production signed index and exercise the common file sender.
        let body = tempfile::tempfile().unwrap();
        body.set_len(SMALL_BYTES).unwrap();
        let mut index = tempfile::tempfile().unwrap();
        Binding::from_staged(&v2)
            .append_index(&mut index, &vec![range_hash; count as usize], &author)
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
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let expected = author.public();
        let (progress, confirmed) = mpsc::unbounded_channel();
        let sent_bytes = Arc::new(AtomicU64::new(0));
        let sender = tokio::spawn({
            let meter = sent_bytes.clone();
            let manifest = manifest.clone();
            async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut channel = SecureChannel::accept(stream, &author).await.unwrap();
                assert_eq!(
                    fetch_conversation(&channel.recv().await.unwrap()),
                    Some((file_conv, feedback))
                );
                send_ranges(
                    &mut channel,
                    &manifest,
                    TransferFiles {
                        meter: Some((&meter, &Default::default())),
                        body: &body,
                        index: &index,
                        index_offset: 0,
                        available: None,
                    },
                    feedback,
                    || true,
                    || true,
                    |count| {
                        progress.send(count).unwrap();
                    },
                )
                .await
            }
        });
        let mut channel = SecureChannel::connect(stream, &recipient, Some(&expected))
            .await
            .unwrap();
        request_fetch(&mut channel, file_conv, feedback)
            .await
            .unwrap();
        Self {
            sent_bytes,
            channel,
            manifest,
            confirmed,
            sender,
            cached_page: None,
        }
    }

    async fn send(&mut self, frame: Frame) {
        self.channel.send(&packet(&frame).unwrap()).await.unwrap();
    }

    async fn ranges(&mut self, missing: Vec<u32>) {
        self.send(Frame::RequestRanges {
            missing: missing.clone(),
        })
        .await;
        let target = tempfile::tempfile().unwrap();
        let len = u64::from(RANGE_BYTES) * (u64::from(*missing.last().unwrap()) + 1);
        target.set_len(len).unwrap();
        let mut receiver = ReceiveFile::new(len).unwrap();
        for index in missing {
            let page = index / PAGE_CHUNKS;
            if self.cached_page != Some(page) {
                assert!(matches!(
                    unpack(&self.channel.recv().await.unwrap()).unwrap(),
                    Frame::SignedIndex(ref digest) if digest.page == page
                ));
                self.cached_page = Some(page);
            }
            let Frame::PlainChunk {
                index: actual,
                hash,
            } = unpack(&self.channel.recv().await.unwrap()).unwrap()
            else {
                panic!("expected payload header");
            };
            assert_eq!(actual, index);
            receive_plain_payload(
                &mut self.channel,
                &mut receiver,
                &target,
                transfer_layout(&self.manifest).unwrap(),
                index,
                hash,
            )
            .await
            .unwrap();
        }
    }

    async fn checkpoint(&mut self, chunks: u32, verifying: bool) {
        self.send(Frame::Checkpoint { chunks, verifying }).await;
        assert_eq!(
            self.confirmed.recv().await.unwrap(),
            chunks.min(self.manifest.chunk_count() - 1)
        );
    }

    async fn finish(mut self) {
        self.send(Frame::Done {
            file_hash: self.manifest.checksum(),
        })
        .await;
        assert!(self.sender.await.unwrap().unwrap());
    }

    async fn assert_timeout(self) {
        let error = tokio::time::timeout(Duration::from_secs(1), self.sender)
            .await
            .expect("file sender should close its bounded wait")
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(
                &error,
                SessionError::Transport(crate::transport::TransportError::Io(error))
                    if error.kind() == io::ErrorKind::TimedOut
            ),
            "expected a sender timeout, got {error:?}"
        );
    }
}

async fn advance(duration: Duration) {
    tokio::time::pause();
    tokio::time::advance(duration).await;
    tokio::time::resume();
}

#[tokio::test]
async fn replica_meter_counts_repeated_payloads_but_not_control_frames() {
    for feedback in [false, true] {
        let mut exchange = Exchange::start(SMALL_BYTES, feedback).await;
        let bytes = exchange.sent_bytes.clone();
        assert_eq!(bytes.load(Ordering::Relaxed), 0);
        exchange.ranges(vec![0]).await;
        exchange.ranges(vec![0, 1]).await;
        exchange.finish().await;
        assert_eq!(bytes.load(Ordering::Relaxed), 3 * u64::from(RANGE_BYTES));
    }
}

#[tokio::test]
async fn ordinary_large_plaintext_batch_cannot_claim_the_verification_budget() {
    for feedback in [true, false] {
        let mut exchange = Exchange::start(LARGE_BYTES, feedback).await;
        exchange.ranges(vec![0]).await;
        // Receiving the bytes does not prove an overlapped sender has
        // finished its native request. A repeated range confirms that the
        // sender has re-entered control handling without renewing its wait.
        exchange.ranges(vec![0]).await;
        advance(CHUNK_IDLE * 2 + Duration::from_secs(1)).await;
        exchange.assert_timeout().await;
    }
}

#[tokio::test]
async fn advancing_cross_source_watermarks_keep_a_parked_lane_available() {
    let mut exchange = Exchange::start(LARGE_BYTES, true).await;
    exchange.ranges(vec![0]).await;
    exchange.checkpoint(1, false).await;
    advance(CHUNK_IDLE + Duration::from_secs(1)).await;
    exchange.checkpoint(2, false).await;
    advance(CHUNK_IDLE + Duration::from_secs(1)).await;
    exchange.ranges(vec![2]).await;
    exchange
        .checkpoint(exchange.manifest.chunk_count(), true)
        .await;
    exchange.finish().await;
}

#[tokio::test]
async fn stalled_cross_source_wait_cannot_claim_the_verification_budget() {
    let mut exchange = Exchange::start(LARGE_BYTES, true).await;
    exchange.ranges(vec![0]).await;
    exchange.checkpoint(1, false).await;
    advance(CHUNK_IDLE * 2 + Duration::from_secs(1)).await;
    exchange.assert_timeout().await;
}

#[tokio::test]
async fn verifier_budget_leaves_room_for_control_and_published_receipt() {
    let mut exchange = Exchange::start(SMALL_BYTES, true).await;
    exchange.ranges(vec![0]).await;
    exchange
        .checkpoint(exchange.manifest.chunk_count(), true)
        .await;
    let scan = verification_timeout(exchange.manifest.size());
    advance(scan + CHUNK_IDLE * 2).await;
    exchange.finish().await;
}

#[tokio::test]
async fn verifier_and_receipt_wait_is_bounded_without_a_final_reply() {
    let mut exchange = Exchange::start(SMALL_BYTES, true).await;
    exchange.ranges(vec![0]).await;
    exchange
        .checkpoint(exchange.manifest.chunk_count(), true)
        .await;
    let scan = verification_timeout(exchange.manifest.size());
    advance(scan + CHUNK_IDLE * 3 + Duration::from_secs(1)).await;
    exchange.assert_timeout().await;
}

#[tokio::test]
async fn legacy_range_resume_can_confirm_after_an_ambiguous_low_range() {
    let mut exchange = Exchange::start(SMALL_BYTES, false).await;
    exchange.ranges(vec![1]).await;
    advance(CHUNK_IDLE + Duration::from_secs(1)).await;
    exchange.finish().await;
}
