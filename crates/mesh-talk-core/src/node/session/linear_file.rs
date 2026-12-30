//! Original-author file transfer. Each turn contains at most eight signed,
//! Noise frames admitted as a bounded contiguous window. Both endpoints derive
//! progress from durable accepted records, so no socket cursor survives disconnect.
use super::*;
use crate::eventlog::Event;
use crate::node::privacy_sync::GuardedSyncStore;
use sha2::{Digest, Sha256};

const PAGE: u32 = 8;
const MAGIC: &[u8; 4] = b"MLF1";
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::node) struct Cursor {
    pub(in crate::node) offer: EventId,
    pub(in crate::node) total: u32,
    pub(in crate::node) next: u32,
    pub(in crate::node) last: Option<EventId>,
}
pub(in crate::node) enum Source<T> {
    Ready(T),
    Preparing,
    Fallback,
}
#[derive(Serialize, Deserialize)]
enum Frame {
    Ready,
    Fallback,
    Preparing,
    Prefix(Cursor),
    Page { count: u32, tail: EventId },
    Chunk(Event),
    Ack(Cursor),
}
fn marker(push: bool) -> [u8; 32] {
    Sha256::digest(if push {
        b"mesh-talk-original-file-push-v1".as_slice()
    } else {
        b"mesh-talk-original-file-pull-v1".as_slice()
    })
    .into()
}
fn packet(frame: &Frame) -> Result<Vec<u8>, SessionError> {
    let mut bytes = MAGIC.to_vec();
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(57 * 1024)
        .serialize_into(&mut bytes, frame)
        .map_err(|e| SessionError::Serialization(e.to_string()))?;
    Ok(bytes)
}
fn unpack(bytes: &[u8]) -> Result<Frame, SessionError> {
    let raw = bytes
        .strip_prefix(MAGIC)
        .ok_or(SessionError::UnexpectedMessage)?;
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(57 * 1024)
        .reject_trailing_bytes()
        .deserialize(raw)
        .map_err(|_| SessionError::UnexpectedMessage)
}

async fn source<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<GuardedSyncStore<'_>>,
    file: ConversationId,
    expected: Option<EventId>,
) -> Result<Option<bool>, SessionError> {
    let mut c = match unpack(&channel.recv().await?)? {
        Frame::Prefix(c) => c,
        Frame::Fallback => return Ok(None),
        _ => return Err(SessionError::UnexpectedMessage),
    };
    let grant = store
        .lock()
        .expect("store lock")
        .original_file_page(file, c)?;
    let grant = match grant {
        Source::Ready(g) if expected.is_none_or(|id| id == g.tail) => g,
        Source::Preparing => {
            channel.send(&packet(&Frame::Preparing)?).await?;
            return Ok(Some(false));
        }
        _ => {
            channel.send(&packet(&Frame::Fallback)?).await?;
            return Ok(None);
        }
    };
    let count = (c.total - c.next).min(PAGE);
    channel
        .send(&packet(&Frame::Page {
            count,
            tail: grant.tail,
        })?)
        .await?;
    for _ in 0..count {
        channel.pace_upload(crate::file::CHUNK_SIZE).await;
        let event = store
            .lock()
            .expect("store lock")
            .original_file_chunk(&grant, c)?;
        c.next += 1;
        c.last = Some(event.id);
        channel.send(&packet(&Frame::Chunk(event))?).await?;
    }
    match unpack(&channel.recv().await?)? {
        Frame::Ack(actual) if actual == c => {
            let complete = c.next == c.total && c.last == Some(grant.tail);
            store
                .lock()
                .expect("store lock")
                .finish_file_page(grant, c.next)?;
            Ok(Some(complete))
        }
        _ => Err(SessionError::UnexpectedMessage),
    }
}
/// Holds only the current authenticated connection's bounded page. Event
/// signatures and parent links are checked by the store before durable admission.
struct PageWindow<T> {
    start: u32,
    count: u32,
    next: u32,
    slots: [Option<T>; PAGE as usize],
}

impl<T> PageWindow<T> {
    fn new(start: u32, count: u32) -> Self {
        Self {
            start,
            count,
            next: start,
            slots: std::array::from_fn(|_| None),
        }
    }

    fn insert(&mut self, seq: u64, value: T) -> Result<(), SessionError> {
        if seq <= u64::from(self.next) || seq > u64::from(self.start) + u64::from(self.count) {
            return Err(SessionError::UnexpectedMessage);
        }
        let slot = &mut self.slots[(seq - u64::from(self.start) - 1) as usize];
        if slot.is_some() {
            return Err(SessionError::UnexpectedMessage);
        }
        *slot = Some(value);
        Ok(())
    }

    fn take_next(&mut self) -> Option<T> {
        let value = self
            .slots
            .get_mut((self.next - self.start) as usize)?
            .take()?;
        self.next += 1;
        Some(value)
    }
}

#[cfg(test)]
#[test]
fn reordered_page_releases_only_contiguous_chunks() {
    let mut page = PageWindow::new(17, 3);
    page.insert(20, 20).unwrap();
    assert!(page.insert(20, 0).is_err());
    assert!(page.insert(17, 0).is_err());
    assert!(page.insert(u64::MAX, 0).is_err());
    assert_eq!(page.take_next(), None);
    page.insert(18, 18).unwrap();
    assert_eq!(page.take_next(), Some(18));
    assert!(page.insert(18, 0).is_err());
    assert_eq!(page.take_next(), None);
    page.insert(19, 19).unwrap();
    assert_eq!(page.take_next(), Some(19));
    assert_eq!(page.take_next(), Some(20));
    assert_eq!(page.take_next(), None);
}

async fn receiver<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<GuardedSyncStore<'_>>,
    file: ConversationId,
    include_saved: bool,
) -> Result<Option<bool>, SessionError> {
    let prefix = store
        .lock()
        .expect("store lock")
        .file_prefix(file, include_saved)?;
    let Some(mut c) = prefix else {
        channel.send(&packet(&Frame::Fallback)?).await?;
        return Ok(None);
    };
    channel.send(&packet(&Frame::Prefix(c))?).await?;
    let (count, tail) = match unpack(&channel.recv().await?)? {
        Frame::Fallback => return Ok(None),
        Frame::Preparing => return Ok(Some(false)),
        Frame::Page { count, tail } if count == (c.total - c.next).min(PAGE) => (count, tail),
        _ => return Err(SessionError::UnexpectedMessage),
    };
    let mut pending = PageWindow::new(c.next, count);
    let mut ready = Vec::with_capacity(count as usize);
    let mut flush_at = None;
    let received = async {
        for _ in 0..count {
            let mut receive = std::pin::pin!(channel.recv());
            let bytes = if let Some(deadline) = flush_at {
                match tokio::time::timeout_at(deadline, receive.as_mut()).await {
                    Ok(result) => result?,
                    Err(_) => {
                        store.lock().expect("store lock").accept_file_page(
                            file,
                            &mut c,
                            std::mem::take(&mut ready),
                        )?;
                        flush_at = None;
                        receive.await?
                    }
                }
            } else {
                receive.await?
            };
            let Frame::Chunk(event) = unpack(&bytes)? else {
                return Err(SessionError::UnexpectedMessage);
            };
            // Preserve the buffered prefix if the terminal ID does not match.
            if event.seq == u64::from(c.total) && event.id != tail {
                return Err(SessionError::UnexpectedMessage);
            }
            pending.insert(event.seq, event)?;
            while let Some(event) = pending.take_next() {
                ready.push(event);
                flush_at
                    .get_or_insert_with(|| tokio::time::Instant::now() + SIGNED_FILE_FLUSH_AFTER);
            }
        }
        Ok(())
    }
    .await;
    // Commit the contiguous prefix even if the peer retired before the full page.
    store
        .lock()
        .expect("store lock")
        .accept_file_page(file, &mut c, ready)?;
    received?;
    if store
        .lock()
        .expect("store lock")
        .file_prefix(file, include_saved)?
        != Some(c)
        || (c.next == c.total && c.last != Some(tail))
    {
        return Err(SessionError::NoProgress);
    }
    channel.send(&packet(&Frame::Ack(c))?).await?;
    Ok(Some(c.next == c.total))
}
pub(in crate::node) async fn request<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<GuardedSyncStore<'_>>,
    file: ConversationId,
    tail: Option<EventId>,
) -> Result<Option<bool>, SessionError> {
    store
        .lock()
        .expect("store lock")
        .bind_session_peer(channel.peer_identity());
    channel
        .send(&encode(&SyncWire::FpRequest(FpRequest {
            conversation: file,
            fingerprint: marker(tail.is_some()),
        }))?)
        .await?;
    let reply = channel.recv().await?;
    if matches!(decode(&reply), Ok(SyncWire::FpResponse(_)))
        || matches!(decode(&reply),Ok(SyncWire::UpgradeRequired{conversation}) if conversation==file)
    {
        return Ok(None);
    }
    if !matches!(unpack(&reply)?, Frame::Ready) {
        return Err(SessionError::UnexpectedMessage);
    }
    if tail.is_some() {
        source(channel, store, file, tail).await
    } else {
        receiver(channel, store, file, false).await
    }
}
pub(in crate::node) async fn serve<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<GuardedSyncStore<'_>>,
    bytes: &[u8],
) -> Result<Option<Served>, SessionError> {
    // Fixed bincode tag, conversation ID and fingerprint. Ignore ordinary frames cheaply.
    if bytes.len() != 4 + 32 + 32 {
        return Ok(None);
    }
    let Ok(SyncWire::FpRequest(probe)) = decode(bytes) else {
        return Ok(None);
    };
    let push = probe.fingerprint == marker(true);
    if !push && probe.fingerprint != marker(false) {
        return Ok(None);
    }
    store
        .lock()
        .expect("store lock")
        .bind_session_peer(channel.peer_identity());
    channel.send(&packet(&Frame::Ready)?).await?;
    if push {
        receiver(channel, store, probe.conversation, true).await?;
    } else {
        source(channel, store, probe.conversation, None).await?;
    }
    Ok(Some(Served::Handled(probe.conversation)))
}

/// Exercise interruption of a negotiated production page between two signed
/// frames. Dropping the channel after this returns leaves no acknowledgment.
#[cfg(test)]
pub(in crate::node) async fn interrupt_pull_after_first<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<GuardedSyncStore<'_>>,
    file: ConversationId,
) {
    store
        .lock()
        .unwrap()
        .bind_session_peer(channel.peer_identity());
    for _ in 0..32 {
        channel
            .send(
                &encode(&SyncWire::FpRequest(FpRequest {
                    conversation: file,
                    fingerprint: marker(false),
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        assert!(matches!(
            unpack(&channel.recv().await.unwrap()).unwrap(),
            Frame::Ready
        ));
        let c = store
            .lock()
            .unwrap()
            .file_prefix(file, false)
            .unwrap()
            .expect("accepted original offer");
        channel
            .send(&packet(&Frame::Prefix(c)).unwrap())
            .await
            .unwrap();
        match unpack(&channel.recv().await.unwrap()).unwrap() {
            Frame::Preparing => continue,
            Frame::Page { count, .. } => assert!(count > 1),
            _ => panic!("original sender failed to qualify its file chain"),
        }
        let Frame::Chunk(first) = unpack(&channel.recv().await.unwrap()).unwrap() else {
            panic!("expected signed chunk")
        };
        store
            .lock()
            .unwrap()
            .accept_file_chunk(file, c, first)
            .unwrap();
        return;
    }
    panic!("parent manifest preparation did not finish");
}
