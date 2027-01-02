//! Negotiated bounded range service. Old peers see an ordinary unmatched probe.
use super::*;
use crate::eventlog::sync::{
    network::{ExportPageBudget, PreparationBudget, RequestedExportStatus},
    range::{
        RangeProgress, RangeReceiverProgress,
        index::{Checkpoint, SummaryFrame},
    },
};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

fn marker() -> [u8; 32] {
    Sha256::digest(b"mesh-talk-range-profile-v2-capability").into()
}
// File-only receivers negotiate a larger ordered page without changing Noise's frame
// limit or the generic history reconciliation budget.
const FILE_PAGE_EVENTS: usize = 8;
const FILE_PAGE_BYTES: usize = 448 * 1024;
const FILE_PAGE_WIRE: usize = FILE_PAGE_BYTES + 1024;

fn file_marker() -> [u8; 32] {
    Sha256::digest(b"mesh-talk-file-range-batch-v1-capability").into()
}

struct RangeProbe {
    conversation: ConversationId,
    ordered: bool,
    file_batch: bool,
}

fn probe(bytes: &[u8]) -> Option<RangeProbe> {
    if InboundFrame::classify(bytes) != InboundFrame::Fingerprint {
        return None;
    }
    let (request, base) = match decode(bytes).ok()? {
        SyncWire::FpRequest(r) => (r, true),
        SyncWire::FpRequestV2(r)
        | SyncWire::FpRequestV3(r)
        | SyncWire::FpRequestV4(r)
        | SyncWire::FpRequestV5(r) => (r, false),
        _ => return None,
    };
    let ordered = request.fingerprint == marker();
    let file_batch = !ordered && request.fingerprint == file_marker();
    if !ordered
        && !file_batch
        && request.fingerprint
            != <[u8; 32]>::from(Sha256::digest(b"mesh-talk-range-profile-v1-capability"))
    {
        return None;
    }
    Some(RangeProbe {
        conversation: request.conversation,
        ordered: base && (ordered || file_batch),
        file_batch: base && file_batch,
    })
}

pub(in crate::node) struct Service<V> {
    view: Option<(ConversationId, V)>,
    token: Option<[u8; 32]>,
    sent: SyncTurnBudget,
    requests: usize,
    continuing: bool,
    ordered: bool,
    file_batch: bool,
}
impl<V> Default for Service<V> {
    fn default() -> Self {
        Self {
            view: None,
            token: None,
            sent: SyncTurnBudget {
                records: 100,
                body_bytes: 512 * 1024,
            },
            requests: 0,
            continuing: true,
            ordered: true,
            file_batch: false,
        }
    }
}
impl<V> Service<V> {
    pub(super) fn has_view(&self) -> bool {
        self.view.is_some()
    }

    pub(in crate::node) fn retire<S: NetworkSyncStore<View = V>>(&mut self, store: &Mutex<S>) {
        if let Some((_, view)) = self.view.take() {
            drop(store.lock().expect("store lock").retain_range_view(view));
        }
    }
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Records {
    scope: ConversationId,
    token: [u8; 32],
    status: u8,
    events: Vec<crate::eventlog::Event>,
    unavailable: Vec<EventId>,
    consumed: usize,
}
fn scope(bytes: &[u8]) -> Option<ConversationId> {
    bytes
        .get(4..36)
        .and_then(|s| s.try_into().ok())
        .map(ConversationId::new)
}

pub(in crate::node) async fn serve<S: NetworkSyncStore, IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<S>,
    state: &mut Service<S::View>,
    bytes: &[u8],
) -> Result<Option<Served>, SessionError> {
    if let Some((scope, view)) = &state.view
        && InboundFrame::classify(bytes) == InboundFrame::DurableHave
        && let Ok(SyncWire::DurableHaveRequest {
            conversation,
            event_id,
        }) = decode(bytes)
        && *scope == conversation
    {
        let stored = {
            let source = store.lock().expect("store lock");
            // A token describes an earlier range root, not readiness or current
            // exact custody. Resumed preparation and later appends must use the
            // independent prepared responder without retiring this continuation.
            if !source.reusable_view(view)? {
                return Ok(None);
            }
            let stored = source.durable_have_in_view(view, &conversation, &event_id)?;
            source.validate_view(view)?;
            stored
        };
        channel
            .send(&encode(&SyncWire::DurableHaveResponse {
                conversation,
                event_id,
                stored,
            })?)
            .await?;
        return Ok(Some(Served::Handled(conversation)));
    }
    let open = probe(bytes).map(|request| {
        state.file_batch = request.file_batch;
        state.ordered = request.ordered;
        request.conversation
    });
    let batch_request = bytes.starts_with(b"MRT2");
    let range = batch_request
        || bytes.starts_with(b"MRT1")
        || bytes.starts_with(b"MRB1")
        || bytes.starts_with(b"MRGQ")
        || bytes.starts_with(b"MRD1")
        || bytes.starts_with(b"MRV1")
        || bytes.starts_with(b"MRF1");
    if open.is_none() && !range {
        return Ok(None);
    }
    let conversation = open
        .or_else(|| scope(bytes))
        .ok_or(SessionError::UnexpectedMessage)?;
    if open.is_some() && state.file_batch {
        let supported = {
            let mut source = store.lock().expect("store lock");
            source.bind_session_peer(channel.peer_identity());
            source.supports_file_chunk_scope(&conversation)?
        };
        if !supported {
            state.retire(store);
            state.file_batch = false;
            channel
                .send(&encode(&SyncWire::FpResponse(FpResponse {
                    matched: false,
                }))?)
                .await?;
            return Ok(Some(Served::Handled(conversation)));
        }
    }
    // Each probe opens a freshly requalified finite snapshot. Qualified cached
    // preparation can resume, but a previous completed snapshot is never reused
    // blindly on a pooled connection after appends or policy changes.
    let keep_building = open.is_some()
        && state.continuing
        && state.view.as_ref().is_some_and(|(scope, view)| {
            *scope == conversation
                && store
                    .lock()
                    .expect("store lock")
                    .validate_view(view)
                    .is_ok()
        });
    if open.is_some() && !keep_building {
        state.retire(store);
        let mut source = store.lock().expect("store lock");
        source.bind_session_peer(channel.peer_identity());
        let view = match source.take_custody_view(&conversation)? {
            Some(view) => view,
            None => source.open_view(&conversation)?,
        };
        state.view = Some((conversation, view));
        state.token = None;
        state.sent = SyncTurnBudget {
            records: 100,
            body_bytes: 512 * 1024,
        };
        state.requests = 0;
        state.continuing = true;
    }
    if open.is_some() {
        state.requests = 0;
        state.sent = SyncTurnBudget {
            records: 100,
            body_bytes: 512 * 1024,
        };
    }
    let (bound, view) = state.view.as_ref().ok_or(SessionError::UnexpectedMessage)?;
    if *bound != conversation {
        return Err(SessionError::UnexpectedMessage);
    }
    state.requests += 1;
    if state.requests > 5 {
        return Err(SessionError::ResourceUnavailable);
    }
    if bytes.starts_with(b"MRF1") {
        if bytes.len() != 37 || bytes[36] > 2 {
            return Err(SessionError::UnexpectedMessage);
        }
        state.continuing = bytes[36] != 1;
        // Publish the completed cut before acknowledging it. Another
        // connection can arrive while this stream is still pooled.
        if !state.continuing {
            state.retire(store);
        }
        channel
            .send(&[b"MRA1".as_slice(), conversation.as_bytes()].concat())
            .await?;
        return Ok(Some(Served::Handled(conversation)));
    }
    if bytes.starts_with(b"MRV1") {
        if bytes.len() != 77 || bytes[76] > 2 {
            return Err(SessionError::UnexpectedMessage);
        }
        let remote_token: [u8; 32] = bytes[36..68].try_into().unwrap();
        let remote_revision = u64::from_le_bytes(bytes[68..76].try_into().unwrap());
        let result = request_ready(
            channel,
            store,
            conversation,
            view,
            remote_token,
            remote_revision,
            state.ordered,
            state.file_batch,
            2,
            100,
            512 * 1024,
        )
        .await?;
        let status = match result {
            Turn::Complete(_) => 1,
            Turn::Limited(_) => 2,
            _ => 0,
        };
        state.continuing = !(status == 1 && bytes[76] == 1);
        if !state.continuing {
            state.retire(store);
        }
        channel
            .send(&[b"MRE1".as_slice(), conversation.as_bytes(), &[status]].concat())
            .await?;
        return Ok(Some(Served::Handled(conversation)));
    }
    let mut meter = mesh_talk_protocol::legacy_round::ExportMeter::default();
    let response = {
        let source = store.lock().expect("store lock");
        let preparing = open.is_some() || bytes.starts_with(b"MRB1");
        // range_prepare owns the entry check for this synchronous turn.
        // All responses still revalidate after encoding, before publication.
        if !preparing {
            source.validate_view(view)?;
        }
        let response = if preparing {
            match source.range_prepare(view) {
                Err(error) if crate::eventlog::sync::range::is_index_capacity_error(&error) => {
                    [b"MRL1".as_slice(), conversation.as_bytes()].concat()
                }
                Err(error) => return Err(error.into()),
                Ok(progress) => match progress {
                    RangeProgress::Unsupported => {
                        encode(&SyncWire::FpResponse(FpResponse { matched: false }))?
                    }
                    RangeProgress::More => [b"MRP1".as_slice(), conversation.as_bytes()].concat(),
                    RangeProgress::Ready {
                        token,
                        revision,
                        count,
                        digest,
                    } => {
                        state.token = Some(token);
                        [
                            b"MRR1".as_slice(),
                            conversation.as_bytes(),
                            &token,
                            &revision.to_le_bytes(),
                            &count.to_le_bytes(),
                            &digest,
                        ]
                        .concat()
                    }
                },
            }
        } else if batch_request || bytes.starts_with(b"MRT1") {
            if batch_request
                && (!state.file_batch || !source.supports_file_chunk_scope(&conversation)?)
            {
                return Err(SessionError::UnexpectedMessage);
            }
            if !state.ordered || bytes.len() < 83 {
                return Err(SessionError::UnexpectedMessage);
            }
            let token: [u8; 32] = bytes[36..68].try_into().unwrap();
            let after = i64::from_le_bytes(bytes[68..76].try_into().unwrap());
            let count = u16::from_le_bytes(bytes[76..78].try_into().unwrap()) as usize;
            let limit = u32::from_le_bytes(bytes[78..82].try_into().unwrap()) as usize;
            let (max_events, max_body, max_wire) = if batch_request {
                (FILE_PAGE_EVENTS, FILE_PAGE_BYTES, FILE_PAGE_WIRE)
            } else {
                (100, 57 * 1024, MAX_PLAINTEXT)
            };
            if state.token != Some(token)
                || after < -1
                || count == 0
                || count > max_events
                || count > state.sent.records
                || limit == 0
                || limit > max_body
                || limit > state.sent.body_bytes
            {
                return Err(SessionError::UnexpectedMessage);
            }
            let anchor_count = bytes[82] as usize;
            if anchor_count > 32 || bytes.len() != 83 + anchor_count * 32 {
                return Err(SessionError::UnexpectedMessage);
            }
            let anchors: Vec<_> = bytes[83..]
                .as_chunks::<32>()
                .0
                .iter()
                .map(|b| EventId::new(*b))
                .collect();
            let (events, next, complete) = source
                .ordered_repair_page(
                    view,
                    after,
                    &anchors,
                    ExportPageBudget {
                        examined: 1000,
                        events: count,
                        encoded_bytes: limit,
                        allocated_bytes: limit.saturating_mul(4),
                    },
                )?
                .ok_or(SessionError::ResourceUnavailable)?;
            if batch_request {
                validate_file_events(&events)?;
            }
            state.sent.charge_events(&events)?;
            meter = source.export_meter(view, &events);
            let payload = bincode::serialize(&OrderedRecords {
                scope: conversation,
                token,
                after,
                next,
                complete,
                events,
            })
            .map_err(|e| SessionError::Serialization(e.to_string()))?;
            if payload.len() + 4 > max_wire {
                return Err(SessionError::ResourceUnavailable);
            }
            [b"MRU1".as_slice(), &payload].concat()
        } else if bytes.starts_with(b"MRGQ") {
            source.range_summary(view, bytes)?
        } else {
            if bytes.len() < 74 {
                return Err(SessionError::UnexpectedMessage);
            }
            let token: [u8; 32] = bytes[36..68].try_into().unwrap();
            let count = usize::from(u16::from_le_bytes(bytes[68..70].try_into().unwrap()));
            let budget = u32::from_le_bytes(bytes[70..74].try_into().unwrap()) as usize;
            if state.token != Some(token)
                || count == 0
                || count > 100
                || budget == 0
                || budget > 1024 * 1024
                || bytes.len() != 74 + count * 32
            {
                return Err(SessionError::UnexpectedMessage);
            }
            let targets: Vec<_> = bytes[74..]
                .as_chunks::<32>()
                .0
                .iter()
                .map(|b| EventId::new(*b))
                .collect();
            let budget = budget
                .min(MAX_PLAINTEXT.saturating_sub(1024 + count * 32))
                .min(state.sent.body_bytes);
            if count > state.sent.records || budget == 0 {
                return Err(SessionError::ResourceUnavailable);
            }
            let page = source.requested_export(
                view,
                &targets,
                ExportPageBudget {
                    examined: 2000,
                    events: count,
                    encoded_bytes: budget,
                    allocated_bytes: budget,
                },
                PreparationBudget::default(),
            )?;
            state.sent.charge_events(&page.events)?;
            meter = source.export_meter(view, &page.events);
            let status = match page.status {
                RequestedExportStatus::Unsupported => 0,
                RequestedExportStatus::Preparing => 1,
                RequestedExportStatus::More => 2,
                RequestedExportStatus::Complete => 3,
            };
            let payload = bincode::serialize(&Records {
                scope: conversation,
                token,
                status,
                events: page.events,
                unavailable: page.unavailable,
                consumed: page.consumed,
            })
            .map_err(|e| SessionError::Serialization(e.to_string()))?;
            if payload.len() + 4 > MAX_PLAINTEXT {
                return Err(SessionError::ResourceUnavailable);
            }
            [b"MRS1".as_slice(), &payload].concat()
        };
        source.validate_view(view)?;
        response
    };
    if batch_request {
        let length =
            u32::try_from(response.len()).map_err(|_| SessionError::ResourceUnavailable)?;
        channel
            .send(&[b"MRX1".as_slice(), &length.to_le_bytes()].concat())
            .await?;
        for block in response.chunks(MAX_PLAINTEXT) {
            store.lock().expect("store lock").validate_view(view)?;
            channel.send(block).await?;
        }
    } else {
        channel.send(&response).await?;
    }
    meter.sent();
    Ok(Some(Served::Handled(conversation)))
}

/// The authenticated stream provides order. The first length bounds allocation and the
/// exact fragment sizes keep a partial or truncated page from advancing the checkpoint.
async fn receive_file_page<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
) -> Result<Vec<u8>, SessionError> {
    let header = channel.recv().await?;
    if header.len() != 8 || !header.starts_with(b"MRX1") {
        return Err(SessionError::UnexpectedMessage);
    }
    let len = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
    if !(4..=FILE_PAGE_WIRE).contains(&len) {
        return Err(SessionError::UnexpectedMessage);
    }
    let mut payload = Vec::with_capacity(len);
    while payload.len() < len {
        let block = channel.recv().await?;
        if block.len() != (len - payload.len()).min(MAX_PLAINTEXT) {
            return Err(SessionError::UnexpectedMessage);
        }
        payload.extend_from_slice(&block);
    }
    Ok(payload)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::node) enum RequestPhase {
    Probe,
    RemotePreparation,
    Forward,
    Finish,
    Reverse,
    // These success-only labels never replace an in-flight failure phase.
    LocalPreparation,
    BothPending,
    Legacy,
}

pub(in crate::node) enum Turn {
    Unsupported,
    More(ApplyReport),
    Limited(ApplyReport),
    Complete(ApplyReport),
}
/// One bounded client turn; local preparations and checkpoints stay with the
/// qualified store view. The caller retains/recycles the authenticated session.
pub(in crate::node) async fn request<S: NetworkSyncStore, IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<S>,
    conversation: ConversationId,
) -> Result<Turn, SessionError> {
    request_profile(
        channel,
        store,
        conversation,
        false,
        &mut RequestPhase::Probe,
    )
    .await
}

pub(in crate::node) async fn request_file<
    S: NetworkSyncStore,
    IO: AsyncRead + AsyncWrite + Unpin,
>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<S>,
    conversation: ConversationId,
) -> Result<Turn, SessionError> {
    match request_profile(channel, store, conversation, true, &mut RequestPhase::Probe).await? {
        Turn::Unsupported => request(channel, store, conversation).await,
        result => Ok(result),
    }
}

pub(super) async fn request_profile<S: NetworkSyncStore, IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<S>,
    conversation: ConversationId,
    file_batch: bool,
    phase: &mut RequestPhase,
) -> Result<Turn, SessionError> {
    store
        .lock()
        .expect("store lock")
        .bind_session_peer(channel.peer_identity());
    channel
        .send(&encode(&SyncWire::FpRequest(FpRequest {
            conversation,
            fingerprint: if file_batch { file_marker() } else { marker() },
        }))?)
        .await?;
    let reply = channel.recv().await?;
    // Beyond the probe a turn can transfer or commit records in either direction.
    *phase = RequestPhase::Forward;
    if matches!(
        decode(&reply),
        Ok(SyncWire::FpResponse(FpResponse { matched: false }))
    ) || matches!(decode(&reply), Ok(SyncWire::UpgradeRequired { conversation: scope }) if scope==conversation)
    {
        return Ok(Turn::Unsupported);
    }
    if reply.len() == 36 && reply.starts_with(b"MRL1") && scope(&reply) == Some(conversation) {
        return Ok(Turn::Limited(ApplyReport::default()));
    }
    if reply.len() == 36 && reply.starts_with(b"MRP1") && scope(&reply) == Some(conversation) {
        *phase = RequestPhase::RemotePreparation;
        return Ok(Turn::More(ApplyReport::default()));
    }
    if reply.len() != 116 || !reply.starts_with(b"MRR1") || scope(&reply) != Some(conversation) {
        return Err(SessionError::UnexpectedMessage);
    }
    let token: [u8; 32] = reply[36..68].try_into().unwrap();
    let revision = u64::from_le_bytes(reply[68..76].try_into().unwrap());
    let view = {
        let mut source = store.lock().expect("store lock");
        match source.take_custody_view(&conversation)? {
            Some(view) => view,
            None => source.open_view(&conversation)?,
        }
    };
    let forward = request_ready(
        channel,
        store,
        conversation,
        &view,
        token,
        revision,
        true,
        file_batch,
        2,
        100,
        512 * 1024,
    )
    .await;
    let ordered_active = match store.lock().expect("store lock").finish_forward_range(view) {
        Ok(ordered) => ordered,
        Err(crate::eventlog::LogError::StaleCursor) if matches!(&forward, Ok(Turn::More(report)) if report.applied > 0) =>
        {
            // Accepted controls can invalidate our own captured authority.
            // Discard that derived view and requalify next turn; its
            // accepted reception work must not become a socket failure.
            return forward;
        }
        Err(error) => return Err(error.into()),
    };
    let forward = forward?;
    let reverse_required = store.lock().expect("store lock").range_reverse_required();
    if !reverse_required || ordered_active {
        *phase = RequestPhase::Finish;
        let status = match &forward {
            Turn::Complete(_) => 1,
            Turn::Limited(_) => 2,
            _ => 0,
        };
        channel
            .send(&[b"MRF1".as_slice(), conversation.as_bytes(), &[status]].concat())
            .await?;
        let ack = channel.recv().await?;
        if ack != [b"MRA1".as_slice(), conversation.as_bytes()].concat() {
            return Err(SessionError::UnexpectedMessage);
        }
        return Ok(forward);
    }
    let mut service = Service {
        file_batch,
        ..Service::default()
    };
    let (source_view, ready) = {
        let mut source = store.lock().expect("store lock");
        let source_view = match source.take_custody_view(&conversation)? {
            Some(view) => view,
            None => source.open_view(&conversation)?,
        };
        let ready = source.range_prepare(&source_view)?;
        (source_view, ready)
    };
    service.view = Some((conversation, source_view));
    let (source_token, source_revision) = match ready {
        RangeProgress::Ready {
            token, revision, ..
        } => (token, revision),
        _ => {
            service.retire(store);
            *phase = RequestPhase::Finish;
            let status = match &forward {
                Turn::Complete(_) => 1,
                Turn::Limited(_) => 2,
                _ => 0,
            };
            channel
                .send(&[b"MRF1".as_slice(), conversation.as_bytes(), &[status]].concat())
                .await?;
            if channel.recv().await? != [b"MRA1".as_slice(), conversation.as_bytes()].concat() {
                return Err(SessionError::UnexpectedMessage);
            }
            if matches!(ready, RangeProgress::More) {
                *phase = RequestPhase::LocalPreparation;
            }
            return Ok(match (ready, forward) {
                (RangeProgress::Unsupported, Turn::Complete(report) | Turn::More(report)) => {
                    Turn::Limited(report)
                }
                (_, Turn::Complete(report) | Turn::More(report)) => Turn::More(report),
                (_, Turn::Limited(report)) => Turn::Limited(report),
                (_, Turn::Unsupported) => Turn::Unsupported,
            });
        }
    };
    service.token = Some(source_token);
    *phase = RequestPhase::Reverse;
    channel
        .send(
            &[
                b"MRV1".as_slice(),
                conversation.as_bytes(),
                &source_token,
                &source_revision.to_le_bytes(),
                &[match &forward {
                    Turn::Complete(_) => 1,
                    Turn::Limited(_) => 2,
                    _ => 0,
                }],
            ]
            .concat(),
        )
        .await?;
    let reverse = async {
        // Two summary queries and one body request at most; terminal frame
        // confirms only completion, never message custody or read state.
        for _ in 0..4 {
            let bytes = channel.recv().await?;
            if bytes.len() == 37
                && bytes.starts_with(b"MRE1")
                && scope(&bytes) == Some(conversation)
            {
                if bytes[36] > 2 {
                    return Err(SessionError::UnexpectedMessage);
                }
                return Ok::<u8, SessionError>(bytes[36]);
            }
            if bytes.starts_with(b"MRV1") || probe(&bytes).is_some() {
                return Err(SessionError::UnexpectedMessage);
            }
            if serve(channel, store, &mut service, &bytes).await?.is_none() {
                return Err(SessionError::UnexpectedMessage);
            }
        }
        Err(SessionError::ResourceUnavailable)
    }
    .await;
    service.retire(store);
    Ok(finish_reverse(forward, reverse?, phase))
}

// Only classify a validated reverse completion. An interrupted wait must
// retain Reverse so its failure is never treated as an opening probe.
fn finish_reverse(forward: Turn, reverse: u8, phase: &mut RequestPhase) -> Turn {
    match (forward, reverse) {
        (Turn::Limited(report), _) | (Turn::Complete(report) | Turn::More(report), 2) => {
            Turn::Limited(report)
        }
        (Turn::Complete(report), 1) => Turn::Complete(report),
        (Turn::Complete(report), _) => Turn::More(report),
        (Turn::More(report), status) => {
            *phase = if status == 1 {
                RequestPhase::Forward
            } else {
                RequestPhase::BothPending
            };
            Turn::More(report)
        }
        (Turn::Unsupported, _) => Turn::Unsupported,
    }
}

async fn request_ready<S: NetworkSyncStore, IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<S>,
    conversation: ConversationId,
    view: &S::View,
    token: [u8; 32],
    revision: u64,
    allow_ordered: bool,
    file_batch: bool,
    summary_rpcs: usize,
    record_limit: usize,
    byte_limit: usize,
) -> Result<Turn, SessionError> {
    let snapshot = {
        let source = store.lock().expect("store lock");
        match source.range_receiver_prepare(view)? {
            RangeReceiverProgress::Ready(s) => s,
            RangeReceiverProgress::More => return Ok(Turn::More(ApplyReport::default())),
            RangeReceiverProgress::Unsupported => return Err(SessionError::ResourceUnavailable),
        }
    };
    let retained = store.lock().expect("store lock").range_checkpoint(view)?;
    let fresh = || {
        Checkpoint::for_reader(
            *conversation.as_bytes(),
            snapshot.token(),
            snapshot.index(),
            revision,
        )
    };
    let mut checkpoint = if let Some(checkpoint) = retained {
        if !checkpoint.valid_reader_binding(
            snapshot.index(),
            *conversation.as_bytes(),
            token,
            snapshot.token(),
            revision,
        )? {
            let replacement = fresh()?;
            store
                .lock()
                .expect("store lock")
                .retain_range_checkpoint(view, replacement)?;
            return Ok(Turn::More(ApplyReport::default()));
        }
        checkpoint
    } else {
        // Construction reads the live root and binds this snapshot. Replies
        // still validate the reader again after each network wait.
        fresh()?
    };

    if let Some(after) = checkpoint.ordered_cursor() {
        if !allow_ordered {
            return Err(SessionError::ResourceUnavailable);
        }
        let record_limit = if file_batch {
            record_limit.min(FILE_PAGE_EVENTS)
        } else {
            record_limit
        };
        let limit = byte_limit.min(if file_batch {
            FILE_PAGE_BYTES
        } else {
            57 * 1024
        });
        channel
            .send(
                &[
                    if file_batch { b"MRT2" } else { b"MRT1" }.as_slice(),
                    conversation.as_bytes(),
                    &token,
                    &after.to_le_bytes(),
                    &(record_limit as u16).to_le_bytes(),
                    &(limit as u32).to_le_bytes(),
                    &[checkpoint.ordered_anchors().len() as u8],
                    checkpoint.ordered_anchors().as_flattened(),
                ]
                .concat(),
            )
            .await?;
        let reply = if file_batch {
            receive_file_page(channel).await?
        } else {
            channel.recv().await?
        };
        if !reply.starts_with(b"MRU1") {
            return Err(SessionError::UnexpectedMessage);
        }
        let response: OrderedRecords = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(reply.len() as u64)
            .reject_trailing_bytes()
            .deserialize(&reply[4..])
            .map_err(|e| SessionError::Serialization(e.to_string()))?;
        validate_ordered_records(&response, conversation, token, after)?;
        if file_batch {
            validate_file_events(&response.events)?;
        }
        SyncTurnBudget {
            records: record_limit,
            body_bytes: limit,
        }
        .charge_events(&response.events)?;
        let mut source = store.lock().expect("store lock");
        source.validate_view(view)?;
        let mut missing_parents = Vec::new();
        let report =
            crate::eventlog::sync::network::apply_received_events(&response.events, |event| {
                let result = source.ingest(event);
                if let Err(crate::eventlog::LogError::MissingParents(ids)) = &result {
                    missing_parents.extend(
                        ids.iter()
                            .take(32usize.saturating_sub(missing_parents.len()))
                            .map(|id| *id.as_bytes()),
                    );
                }
                result
            })?;
        if applied_view_invalidated(&*source, view, &report)? {
            return Ok(Turn::More(report));
        }
        if !file_batch && checkpoint.ordered_is_warm() && report.applied > 0 {
            checkpoint.acknowledge_ordered_page(response.next, true);
        } else if !missing_parents.is_empty() {
            checkpoint.begin_ordered_repair_with_anchors(&missing_parents);
        } else if !report.rejected.is_empty() {
            return Err(SessionError::ResourceUnavailable);
        } else {
            checkpoint.acknowledge_ordered_page(response.next, response.complete);
        }
        source.retain_range_checkpoint(view, checkpoint)?;
        return Ok(Turn::More(report));
    }
    let mut missing = Vec::new();
    // The probe and optional body fetch consume the other two turn RPCs.
    for _ in 0..summary_rpcs {
        let Some(prefix) = checkpoint.next_query() else {
            break;
        };
        store.lock().expect("store lock").validate_view(view)?;
        let request = [
            b"MRGQ".as_slice(),
            conversation.as_bytes(),
            &token,
            &prefix.bits().to_le_bytes(),
            &prefix.key(),
        ]
        .concat();
        channel.send(&request).await?;
        let reply = channel.recv().await?;
        store.lock().expect("store lock").validate_view(view)?;
        let frame = SummaryFrame::decode(&reply, *conversation.as_bytes(), token)
            .ok_or(SessionError::UnexpectedMessage)?;
        match checkpoint.accept_reader(
            snapshot.index(),
            *conversation.as_bytes(),
            token,
            snapshot.token(),
            revision,
            frame,
        )? {
            Ok(ids) => missing.extend(ids),
            Err(crate::eventlog::sync::range::index::RemoteError::Invalidated) => {
                store.lock().expect("store lock").retain_range_checkpoint(
                    view,
                    Checkpoint::for_reader(
                        *conversation.as_bytes(),
                        snapshot.token(),
                        snapshot.index(),
                        revision,
                    )?,
                )?;
                return Ok(Turn::More(ApplyReport::default()));
            }
            Err(_) => return Err(SessionError::UnexpectedMessage),
        }
    }

    let mut report = ApplyReport::default();
    if !missing.is_empty() {
        if missing.len() > record_limit {
            return Err(SessionError::ResourceUnavailable);
        }
        let mut request = [
            b"MRD1".as_slice(),
            conversation.as_bytes(),
            &token,
            &(missing.len() as u16).to_le_bytes(),
            &((MAX_PLAINTEXT.saturating_sub(8192).min(byte_limit)) as u32).to_le_bytes(),
        ]
        .concat();
        for id in &missing {
            request.extend_from_slice(id);
        }
        channel.send(&request).await?;
        let reply = channel.recv().await?;
        if !reply.starts_with(b"MRS1") || reply.len() > MAX_PLAINTEXT {
            return Err(SessionError::UnexpectedMessage);
        }
        let mut response: Records = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit((1024 * 1024 + 16 * 1024) as u64)
            .reject_trailing_bytes()
            .deserialize(&reply[4..])
            .map_err(|e| SessionError::Serialization(e.to_string()))?;
        let mut deferred = prepare_requested_records(
            &mut response,
            conversation,
            token,
            &missing,
            SyncTurnBudget {
                records: record_limit,
                body_bytes: byte_limit,
            },
        )?;
        let mut missing_parents = Vec::new();
        {
            let mut source = store.lock().expect("store lock");
            source.validate_view(view)?;
            report =
                crate::eventlog::sync::network::apply_received_events(&response.events, |event| {
                    let result = source.ingest(event);
                    if let Err(crate::eventlog::LogError::MissingParents(ids)) = &result {
                        missing_parents.extend(
                            ids.iter()
                                .take(32usize.saturating_sub(missing_parents.len()))
                                .map(|id| *id.as_bytes()),
                        );
                    }
                    result
                })?;
            if applied_view_invalidated(&*source, view, &report)? {
                return Ok(Turn::More(report));
            }
        }
        if !missing_parents.is_empty() && allow_ordered {
            checkpoint.begin_ordered_repair_with_anchors(&missing_parents);
            if file_batch && !checkpoint.ordered_is_warm() {
                // Sparse overlap gives a hash-selected child anywhere in the file.
                // Walk its signed chain forward once rather than repeatedly fetching
                // windows backwards from that child looking for the missing prefix.
                checkpoint.begin_ordered_repair_with_anchors(&[]);
            }
            store
                .lock()
                .expect("store lock")
                .retain_range_checkpoint(view, checkpoint)?;
            return Ok(Turn::More(report));
        }
        let unavailable: Vec<_> = response
            .unavailable
            .iter()
            .map(|id| *id.as_bytes())
            .chain(report.rejected.iter().map(|(id, _)| *id.as_bytes()))
            .collect();
        for (id, _) in &report.rejected {
            deferred.push(*id.as_bytes());
        }
        checkpoint.mark_unavailable(&unavailable);
        checkpoint.defer_missing(&deferred);
    }
    let turn = if !checkpoint.has_pending() {
        Turn::Complete(report)
    } else if !checkpoint.has_unblocked_pending() {
        Turn::Limited(report)
    } else {
        Turn::More(report)
    };
    store
        .lock()
        .expect("store lock")
        .retain_range_checkpoint(view, checkpoint)?;
    Ok(turn)
}

/// An accepted batch can change principal controls. This is unfinished work,
/// never a completed comparison, and the old cursor must not be retained.
/// Staleness before admission or without any accepted record remains an error.
fn applied_view_invalidated<S: NetworkSyncStore>(
    source: &S,
    view: &S::View,
    report: &ApplyReport,
) -> Result<bool, SessionError> {
    if report.applied == 0 {
        return Ok(false);
    }
    match source.validate_view(view) {
        Ok(()) => Ok(false),
        Err(crate::eventlog::LogError::StaleCursor) => Ok(true),
        Err(error) => Err(error.into()),
    }
}

fn prepare_requested_records(
    response: &mut Records,
    conversation: ConversationId,
    token: [u8; 32],
    requested: &[[u8; 32]],
    mut budget: SyncTurnBudget,
) -> Result<Vec<[u8; 32]>, SessionError> {
    let deferred = validate_records(response, conversation, token, requested)?;
    budget.charge_events(&response.events)?;
    // Range leaves name content hashes. A single bounded reply can contain a
    // child before its parent, including the controls that authorize its scope.
    // Order only included dependencies. The ingest gate still verifies every
    // signed event and reports absent external parents to ordered repair.
    if response.events.len() > 1 {
        let count = response.events.len();
        response.events =
            crate::eventlog::sync::causal_events(std::mem::take(&mut response.events));
        if response.events.len() != count {
            return Err(SessionError::UnexpectedMessage);
        }
    }
    Ok(deferred)
}

fn validate_records(
    response: &Records,
    conversation: ConversationId,
    token: [u8; 32],
    requested: &[[u8; 32]],
) -> Result<Vec<[u8; 32]>, SessionError> {
    if response.scope != conversation
        || response.token != token
        || response.events.len() > 200
        || response.consumed > requested.len()
    {
        return Err(SessionError::UnexpectedMessage);
    }
    if response.status == 0 {
        return Err(SessionError::ResourceUnavailable);
    }
    if response.status > 3 || (response.status == 3 && response.consumed != requested.len()) {
        return Err(SessionError::UnexpectedMessage);
    }
    let expected: HashSet<_> = requested[..response.consumed].iter().copied().collect();
    let mut seen = HashSet::new();
    for event in &response.events {
        if event.conversation_id != conversation
            || !expected.contains(event.id.as_bytes())
            || !seen.insert(*event.id.as_bytes())
        {
            return Err(SessionError::UnexpectedMessage);
        }
    }
    let mut deferred = requested[response.consumed..].to_vec();
    for id in &response.unavailable {
        if !expected.contains(id.as_bytes()) || !seen.insert(*id.as_bytes()) {
            return Err(SessionError::UnexpectedMessage);
        }
        deferred.push(*id.as_bytes());
    }
    if seen != expected {
        return Err(SessionError::UnexpectedMessage);
    }
    Ok(deferred)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_continuation_separates_forward_reverse_and_both_after_the_reply() {
        use RequestPhase::*;
        for (done, status, expected) in [
            (true, 0, Reverse),
            (false, 1, Forward),
            (false, 0, BothPending),
        ] {
            let mut phase = Reverse;
            let report = ApplyReport::default();
            let forward = if done {
                Turn::Complete(report)
            } else {
                Turn::More(report)
            };
            assert!(matches!(
                finish_reverse(forward, status, &mut phase),
                Turn::More(_)
            ));
            assert_eq!(phase, expected);
        }
        let mut phase = Reverse;
        assert!(matches!(
            finish_reverse(Turn::Complete(ApplyReport::default()), 1, &mut phase),
            Turn::Complete(_)
        ));
        assert!(matches!(
            finish_reverse(Turn::More(ApplyReport::default()), 2, &mut phase),
            Turn::Limited(_)
        ));
        assert!(matches!(
            finish_reverse(Turn::Limited(ApplyReport::default()), 0, &mut phase),
            Turn::Limited(_)
        ));
        assert_eq!(phase, Reverse);
    }

    fn event(seq: u64) -> crate::eventlog::Event {
        crate::eventlog::Event::new(
            &crate::identity::device::DeviceIdentity::generate(),
            ConversationId::new([7; 32]),
            seq,
            vec![],
            seq,
            0,
            EventKind::Message,
            vec![1; 32],
        )
    }
    #[test]
    fn requested_range_page_installs_parent_before_child_with_inverted_clocks() {
        let identity = crate::identity::device::DeviceIdentity::generate();
        let scope = ConversationId::new([8; 32]);
        let parent = crate::eventlog::Event::new(
            &identity,
            scope,
            1,
            vec![],
            9,
            0,
            EventKind::MembershipChange,
            vec![],
        );
        let child = crate::eventlog::Event::new(
            &identity,
            scope,
            2,
            vec![parent.id],
            1,
            0,
            EventKind::MembershipChange,
            vec![],
        );
        let requested = [*child.id.as_bytes(), *parent.id.as_bytes()];
        let mut page = Records {
            scope,
            token: [1; 32],
            status: 3,
            events: vec![child, parent],
            unavailable: vec![],
            consumed: 2,
        };
        prepare_requested_records(
            &mut page,
            scope,
            [1; 32],
            &requested,
            SyncTurnBudget::default(),
        )
        .unwrap();
        let mut log = crate::eventlog::store::EventLog::default();
        let admitted =
            crate::eventlog::sync::network::apply_received_events(&page.events, |event| {
                log.append(event)
            })
            .unwrap();
        assert_eq!(
            admitted.applied, 2,
            "both bodies must commit in one page: {admitted:?}"
        );
        assert!(admitted.rejected.is_empty());
    }

    #[test]
    fn duplicate_records_cannot_acknowledge_missing_target() {
        let a = event(1);
        let b = event(2);
        let request = [*a.id.as_bytes(), *b.id.as_bytes()];
        let response = Records {
            scope: a.conversation_id,
            token: [1; 32],
            status: 3,
            events: vec![a.clone(), a.clone()],
            unavailable: vec![],
            consumed: 2,
        };
        assert!(validate_records(&response, a.conversation_id, [1; 32], &request).is_err());
    }
    #[test]
    fn partial_body_page_defers_only_uncommitted_targets() {
        let a = event(1);
        let b = event(2);
        let request = [*a.id.as_bytes(), *b.id.as_bytes()];
        let response = Records {
            scope: a.conversation_id,
            token: [1; 32],
            status: 2,
            events: vec![a.clone()],
            unavailable: vec![],
            consumed: 1,
        };
        assert_eq!(
            validate_records(&response, a.conversation_id, [1; 32], &request).unwrap(),
            vec![*b.id.as_bytes()]
        );
    }
    #[test]
    fn unavailable_targets_stay_pending_and_scope_is_checked() {
        let a = event(1);
        let request = [*a.id.as_bytes()];
        let response = Records {
            scope: a.conversation_id,
            token: [1; 32],
            status: 3,
            events: vec![],
            unavailable: vec![a.id],
            consumed: 1,
        };
        assert_eq!(
            validate_records(&response, a.conversation_id, [1; 32], &request).unwrap(),
            request
        );
        assert!(
            validate_records(&response, ConversationId::new([8; 32]), [1; 32], &request).is_err()
        );
    }
}

#[cfg(test)]
mod production_tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
    };
    use std::sync::Arc;
    #[test]
    fn range_probe_preserves_versioned_capability_flags_and_strict_decoding() {
        let conversation = ConversationId::new([4; 32]);
        let legacy: [u8; 32] = Sha256::digest(b"mesh-talk-range-profile-v1-capability").into();
        for fingerprint in [legacy, marker(), file_marker(), [0; 32]] {
            let r = FpRequest {
                conversation,
                fingerprint,
            };
            for (base, wire) in [
                (true, SyncWire::FpRequest(r.clone())),
                (false, SyncWire::FpRequestV2(r.clone())),
                (false, SyncWire::FpRequestV3(r.clone())),
                (false, SyncWire::FpRequestV4(r.clone())),
                (false, SyncWire::FpRequestV5(r)),
            ] {
                let mut bytes = encode(&wire).unwrap();
                assert_eq!(InboundFrame::classify(&bytes), InboundFrame::Fingerprint);
                if fingerprint == [0; 32] {
                    assert!(probe(&bytes).is_none());
                } else {
                    let admitted = probe(&bytes).unwrap();
                    assert_eq!(admitted.conversation, conversation);
                    assert_eq!(admitted.ordered, base && fingerprint != legacy);
                    assert_eq!(admitted.file_batch, base && fingerprint == file_marker());
                }
                bytes.push(0);
                assert!(probe(&bytes).is_none());
            }
        }
    }

    #[tokio::test]
    async fn file_batch_downgrades_to_range_and_rejects_invalid_fragment_lengths() {
        let dir = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let announce = Announce::new_with_account(&peer, &Account::generate(), "Sender", 9);
        let (receiver, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &announce,
        );
        let scope = ConversationId::new([91; 32]);
        let (a, b) = tokio::io::duplex(128 * 1024);
        let remote = peer.public();
        let task = tokio::spawn(async move {
            let mut channel = SecureChannel::accept(b, &peer).await.unwrap();
            for (expected, reply) in [
                (
                    file_marker(),
                    encode(&SyncWire::FpResponse(FpResponse { matched: false })).unwrap(),
                ),
                (marker(), [b"MRP1".as_slice(), scope.as_bytes()].concat()),
            ] {
                assert!(
                    matches!(decode(&channel.recv().await.unwrap()), Ok(SyncWire::FpRequest(r)) if r.conversation == scope && r.fingerprint == expected)
                );
                channel.send(&reply).await.unwrap();
            }
            channel
                .send(
                    &encode(&SyncWire::FpRequest(FpRequest {
                        conversation: scope,
                        fingerprint: file_marker(),
                    }))
                    .unwrap(),
                )
                .await
                .unwrap();
            assert!(matches!(
                decode(&channel.recv().await.unwrap()),
                Ok(SyncWire::FpResponse(FpResponse { matched: false }))
            ));
            for len in [FILE_PAGE_WIRE + 1, MAX_PLAINTEXT + 1] {
                channel
                    .send(&[b"MRX1".as_slice(), &(len as u32).to_le_bytes()].concat())
                    .await
                    .unwrap();
            }
            channel.send(&[1, 2, 3]).await.unwrap();
        });
        let mut channel = SecureChannel::connect(a, &receiver.identity, Some(&remote))
            .await
            .unwrap();
        let store = receiver.pull_sync_store(&remote);
        assert!(matches!(
            request_file(&mut channel, &store, scope).await.unwrap(),
            Turn::More(_)
        ));
        // A negotiated file batch cannot be opened on an arbitrary history scope.
        let request = channel.recv().await.unwrap();
        let responder = receiver.serve_sync_store(&remote);
        assert!(
            serve(&mut channel, &responder, &mut Service::default(), &request)
                .await
                .unwrap()
                .is_some()
        );
        for _ in 0..2 {
            assert!(matches!(
                receive_file_page(&mut channel).await,
                Err(SessionError::UnexpectedMessage)
            ));
        }
        task.await.unwrap();
    }

    async fn group_pair() -> (
        [tempfile::TempDir; 2],
        Arc<crate::node::Node>,
        Arc<crate::node::Node>,
        ConversationId,
    ) {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let left_id = DeviceIdentity::generate();
        let left_account = Account::generate();
        let right_id = DeviceIdentity::generate();
        let right_account = Account::generate();
        let left_proof = Announce::new_with_account(&left_id, &left_account, "Left", 9);
        let right_proof = Announce::new_with_account(&right_id, &right_account, "Right", 9);
        let (left, _, _) = crate::node::test_support::node_with_files(
            dirs[0].path(),
            left_id,
            left_account,
            &right_proof,
        );
        let (right, _, _) = crate::node::test_support::node_with_files(
            dirs[1].path(),
            right_id,
            right_account,
            &left_proof,
        );
        left.cached_peer_snapshot_async().await.unwrap();
        right.cached_peer_snapshot_async().await.unwrap();
        let group = left
            .create_channel("Range production", vec![right.identity.public()])
            .await
            .unwrap();
        left.await_channel_metadata(group).await.unwrap();
        // Bootstrap signed group authority before content transfer; the range
        // protocol must never infer membership from an advertised message ID.
        let authority = left.log.lock().unwrap().events(&group).unwrap();
        for event in authority {
            right.log.lock().unwrap().append_durable(event).unwrap();
        }
        crate::node::test_support::settle_group_metadata(&right, group);
        (dirs, left, right, group)
    }

    #[tokio::test]
    async fn range_continuation_checks_entry_once_and_rejects_policy_changes() {
        let (_dirs, left, right, group) = group_pair().await;
        let (a, b) = tokio::io::duplex(65536);
        let expected = left.identity.public();
        let (client, server) = tokio::join!(
            SecureChannel::connect(a, &right.identity, Some(&expected)),
            SecureChannel::accept(b, &left.identity),
        );
        let mut client = client.unwrap();
        let mut server = server.unwrap();
        let store = left.serve_sync_store(server.peer_identity());
        let view = {
            let mut source = store.lock().unwrap();
            source.bind_session_peer(server.peer_identity());
            let view = source.open_view(&group).unwrap();
            assert!((0..64).any(|_| matches!(
                source.range_prepare(&view).unwrap(),
                RangeProgress::Ready { .. }
            )));
            view
        };
        let mut state = Service {
            view: Some((group, view)),
            ..Default::default()
        };
        let request = [b"MRB1".as_slice(), group.as_bytes()].concat();
        let checks = || store.lock().unwrap().qualification_counts().1;
        let before = checks();
        serve(&mut server, &store, &mut state, &request)
            .await
            .unwrap()
            .expect("handled continuation");
        assert_eq!(
            checks() - before,
            3,
            "entry, prepared root and encoded reply"
        );
        assert!(client.recv().await.unwrap().starts_with(b"MRR1"));

        left.privacy
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let before = checks();
        assert!(matches!(
            serve(&mut server, &store, &mut state, &request).await,
            Err(SessionError::Store(crate::eventlog::LogError::StaleCursor))
        ));
        assert_eq!(checks() - before, 1, "reject before touching the range");
    }

    #[tokio::test]
    async fn production_pull_finish_requires_ack_and_recovers_after_responder_upgrade() {
        let (_dirs, left, right, group) = group_pair().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected = left.identity.public();
        let server = tokio::spawn(async move {
            {
                let (socket, _) = listener.accept().await.unwrap();
                let mut channel = SecureChannel::accept(socket, &left.identity).await.unwrap();
                let store = left.serve_sync_store(channel.peer_identity());
                let mut state = Service::default();
                loop {
                    let frame = channel.recv().await.unwrap();
                    if frame.starts_with(b"MRF1") {
                        // Earlier listeners dispatched this to the file decoder and closed.
                        assert_eq!(frame.len(), 37);
                        assert_eq!(scope(&frame), Some(group));
                        state.retire(&store);
                        break;
                    }
                    assert!(
                        serve(&mut channel, &store, &mut state, &frame)
                            .await
                            .unwrap()
                            .is_some()
                    );
                }
            }
            let (socket, _) = listener.accept().await.unwrap();
            let channel = SecureChannel::accept(socket, &left.identity).await.unwrap();
            left.serve_connection(channel).await;
        });
        let connect = || async {
            let socket = tokio::net::TcpStream::connect(addr).await.unwrap();
            SecureChannel::connect(socket, &right.identity, Some(&expected))
                .await
                .unwrap()
        };
        let mut channel = connect().await;
        let store = right.pull_sync_store(channel.peer_identity());
        let mut phase = RequestPhase::Probe;
        for _ in 0..32 {
            match request_profile(&mut channel, &store, group, false, &mut phase).await {
                Ok(Turn::More(_)) => continue,
                Err(SessionError::Transport(crate::transport::TransportError::Io(error))) => {
                    assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
                    assert_eq!(phase, RequestPhase::Finish);
                    break;
                }
                _ => panic!("a missing finish acknowledgement cannot complete a turn"),
            }
        }
        assert_eq!(phase, RequestPhase::Finish);
        drop(channel);
        let mut channel = connect().await;
        for _ in 0..32 {
            match request(&mut channel, &store, group).await.unwrap() {
                Turn::More(_) => continue,
                Turn::Complete(_) => {
                    drop(channel);
                    server.await.unwrap();
                    return;
                }
                _ => panic!("expected a supported exchange after upgrade"),
            }
        }
        panic!("recovery must converge after responder upgrade");
    }

    #[tokio::test]
    async fn production_pull_finish_is_acknowledged_and_stream_remains_reusable() {
        let (_dirs, left, right, group) = group_pair().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected = left.identity.public();
        let responder = Arc::clone(&left);
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let channel = SecureChannel::accept(socket, &left.identity).await.unwrap();
            left.serve_connection(channel).await;
        });
        let socket = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut channel = SecureChannel::connect(socket, &right.identity, Some(&expected))
            .await
            .unwrap();
        let store = right.pull_sync_store(channel.peer_identity());
        let mut previous = None;
        for _ in 0..2 {
            let mut complete = false;
            for _ in 0..32 {
                match request(&mut channel, &store, group).await.unwrap() {
                    Turn::Complete(_) => {
                        complete = true;
                        break;
                    }
                    Turn::More(_) => continue,
                    _ => panic!("expected a supported range exchange"),
                }
            }
            assert!(complete);
            // A second connection must be able to use the finished index
            // while the original stream is still pooled.
            let other = responder.serve_sync_store(&right.identity.public());
            let mut source = other.lock().unwrap();
            source.bind_session_peer(&right.identity.public());
            let view = source
                .take_custody_view(&group)
                .unwrap()
                .expect("terminal acknowledgement must release the index");
            let RangeProgress::Ready { token, .. } = source.range_prepare(&view).unwrap() else {
                panic!("finished index must not require another preparation page");
            };
            if let Some(prior) = previous.replace(token) {
                assert_eq!(token, prior);
            }
            assert!(source.retain_range_view(view).unwrap().is_none());
        }
        drop(channel);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn range_production_group_turns_converge_both_directions_and_refresh_pooled_view() {
        let (_dirs, left, right, group) = group_pair().await;
        let left_message = left
            .append_event_with_profile_parent(group, EventKind::Message, vec![1], None)
            .unwrap();
        // More than a body window of strict parent-linked events forces repair
        // when ID-prefix discovery encounters a child before its ancestor.
        for _ in 0..201 {
            left.append_event_with_profile_parent(group, EventKind::Message, vec![5], None)
                .unwrap();
        }
        let right_message = right
            .append_event_with_profile_parent(group, EventKind::Message, vec![2], None)
            .unwrap();
        let (a, b) = tokio::io::duplex(256 * 1024);
        let server = Arc::clone(&left);
        let task = tokio::spawn(async move {
            let mut channel = SecureChannel::accept(b, &server.identity).await.unwrap();
            let store = server.serve_sync_store(channel.peer_identity());
            let mut state = Service::default();
            while let Ok(bytes) = channel.recv().await {
                if serve(&mut channel, &store, &mut state, &bytes)
                    .await
                    .unwrap()
                    .is_none()
                {
                    panic!("range fixture must not downgrade to full Have");
                }
            }
            state.retire(&store);
        });
        let mut channel = SecureChannel::connect(a, &right.identity, Some(&left.identity.public()))
            .await
            .unwrap();
        let store = right.sync_store(channel.peer_identity());
        let mut complete = false;
        let mut concurrent_appends = Vec::new();
        for _ in 0..1024 {
            match request(&mut channel, &store, group).await.unwrap() {
                Turn::Complete(_) => {
                    complete = true;
                    break;
                }
                Turn::More(_) => {
                    let (_, id) = left
                        .append_event_with_profile_parent(group, EventKind::Message, vec![4], None)
                        .unwrap();
                    concurrent_appends.push(id);
                    tokio::task::yield_now().await;
                }
                Turn::Unsupported => panic!("production group source must negotiate ranges"),
                Turn::Limited(_) => panic!("small fixture must not hit policy limits"),
            }
        }
        assert!(
            complete,
            "a captured cut must finish despite concurrent appends"
        );
        assert!(!concurrent_appends.is_empty());
        assert!(
            right
                .log
                .lock()
                .unwrap()
                .get(&left_message.1)
                .unwrap()
                .is_some()
        );
        assert!(
            left.log
                .lock()
                .unwrap()
                .get(&right_message.1)
                .unwrap()
                .is_some()
        );
        let later = left
            .append_event_with_profile_parent(group, EventKind::Message, vec![3], None)
            .unwrap();

        complete = false;
        // The first phase appends on every bounded More turn. Its cold
        // authority replay can leave hundreds of additional records for this
        // pooled refresh, each still processed under the normal turn budget.
        for _ in 0..8192 {
            if matches!(
                request(&mut channel, &store, group).await.unwrap(),
                Turn::Complete(_)
            ) {
                complete = true;
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(complete);
        assert!(
            right.log.lock().unwrap().get(&later.1).unwrap().is_some(),
            "a completed pooled snapshot must not hide a later append"
        );
        for id in concurrent_appends {
            assert!(
                right.log.lock().unwrap().get(&id).unwrap().is_some(),
                "the next fresh pooled snapshot must include concurrent appends"
            );
        }
        // Accepted owner controls invalidate the receiver's captured principal
        // view. The pooled protocol must yield/requalify, not close its socket
        // or pretend that this now-obsolete comparison completed.
        left.rename_channel(group, "Range production renamed")
            .await
            .unwrap();
        let rename = left
            .log
            .lock()
            .unwrap()
            .events(&group)
            .unwrap()
            .into_iter()
            .find(|event| event.kind == EventKind::ChannelRename)
            .expect("real owner rename");
        complete = false;
        for _ in 0..8192 {
            if matches!(
                request(&mut channel, &store, group).await.unwrap(),
                Turn::Complete(_)
            ) {
                complete = true;
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            complete,
            "an accepted control must requalify and converge on the same stream"
        );
        assert_eq!(
            right.log.lock().unwrap().get(&rename.id).unwrap(),
            Some(rename)
        );
        drop(store);
        drop(channel);
        task.await.unwrap();
    }
}

#[cfg(test)]
mod limited_frontier_tests {
    use super::*;
    use crate::eventlog::sync::range::index::RangeIndex;
    #[test]
    fn completed_checkpoint_revalidates_new_remote_ready_before_skipping_queries() {
        let local = RangeIndex::default();
        let mut remote = RangeIndex::default();
        let mut checkpoint = Checkpoint::for_remote([7; 32], [9; 32], &local, remote.revision());
        let prefix = checkpoint.next_query().unwrap();
        checkpoint
            .accept_query(
                &local,
                [7; 32],
                [8; 32],
                [9; 32],
                remote.revision(),
                remote.frame([7; 32], [8; 32], prefix),
            )
            .unwrap();
        assert!(!checkpoint.has_pending());
        assert!(checkpoint.valid_remote_binding(
            &local,
            [7; 32],
            [8; 32],
            [9; 32],
            remote.revision()
        ));
        assert!(!checkpoint.valid_remote_binding(
            &local,
            [7; 32],
            [6; 32],
            [9; 32],
            remote.revision()
        ));
        remote.insert([1; 32]);
        assert!(!checkpoint.valid_remote_binding(
            &local,
            [7; 32],
            [8; 32],
            [9; 32],
            remote.revision()
        ));
    }
    #[test]
    fn unavailable_only_frontier_is_limited_without_claiming_completion() {
        let local = RangeIndex::default();
        let mut remote = RangeIndex::default();
        remote.insert([1; 32]);
        let mut checkpoint = Checkpoint::for_remote([7; 32], [9; 32], &local, remote.revision());
        let prefix = checkpoint.next_query().unwrap();
        let missing = checkpoint
            .accept_query(
                &local,
                [7; 32],
                [8; 32],
                [9; 32],
                remote.revision(),
                remote.frame([7; 32], [8; 32], prefix),
            )
            .unwrap();
        checkpoint.mark_unavailable(&missing);
        checkpoint.defer_missing(&missing);
        assert!(checkpoint.has_pending());
        assert!(!checkpoint.has_unblocked_pending());
    }
    #[test]
    fn unavailable_target_does_not_displace_unconsumed_targets() {
        let local = RangeIndex::default();
        let mut remote = RangeIndex::default();
        remote.insert([1; 32]);
        remote.insert([2; 32]);
        let mut checkpoint = Checkpoint::for_remote([7; 32], [9; 32], &local, remote.revision());
        let prefix = checkpoint.next_query().unwrap();
        checkpoint
            .accept_query(
                &local,
                [7; 32],
                [8; 32],
                [9; 32],
                remote.revision(),
                remote.frame([7; 32], [8; 32], prefix),
            )
            .unwrap();
        checkpoint.mark_unavailable(&[[1; 32]]);
        // Body-page continuation defers its unconsumed suffix before unavailable IDs.
        checkpoint.defer_missing(&[[2; 32], [1; 32]]);
        assert!(checkpoint.has_unblocked_pending());
        assert_eq!(checkpoint.next_query().unwrap().key(), [2; 32]);
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct OrderedRecords {
    scope: ConversationId,
    token: [u8; 32],
    after: i64,
    next: i64,
    complete: bool,
    events: Vec<crate::eventlog::Event>,
}

/// Batching raises only the page limit. Every original signed chunk still fits
/// the existing single-record ordered repair budget.
fn validate_file_events(events: &[crate::eventlog::Event]) -> Result<(), SessionError> {
    if events.len() > FILE_PAGE_EVENTS
        || events.iter().any(|event| {
            event.kind != EventKind::Message
                || !bincode::serialized_size(event).is_ok_and(|size| size <= 57 * 1024)
        })
    {
        return Err(SessionError::UnexpectedMessage);
    }
    Ok(())
}

fn validate_ordered_records(
    response: &OrderedRecords,
    conversation: ConversationId,
    token: [u8; 32],
    after: i64,
) -> Result<(), SessionError> {
    let mut seen = HashSet::new();
    if response.scope != conversation
        || response.token != token
        || response.after != after
        || response.next < after
        || ((!response.complete || !response.events.is_empty()) && response.next == after)
        || response
            .events
            .iter()
            .any(|e| e.conversation_id != conversation || !seen.insert(e.id))
    {
        return Err(SessionError::UnexpectedMessage);
    }
    Ok(())
}

#[cfg(test)]
mod ordered_wire_tests {
    use super::*;
    #[test]
    fn file_batch_keeps_the_single_signed_record_limit() {
        let who = crate::identity::device::DeviceIdentity::generate();
        let chunk = |kind, len| {
            crate::eventlog::Event::new(
                &who,
                ConversationId::new([4; 32]),
                1,
                vec![],
                1,
                0,
                kind,
                vec![0; len],
            )
        };
        let event = chunk(EventKind::Message, crate::file::CHUNK_SIZE + 16);
        assert!(validate_file_events(&vec![event.clone(); FILE_PAGE_EVENTS]).is_ok());
        assert!(validate_file_events(&vec![event; FILE_PAGE_EVENTS + 1]).is_err());
        assert!(validate_file_events(&[chunk(EventKind::Message, 57 * 1024)]).is_err());
        assert!(validate_file_events(&[chunk(EventKind::MembershipChange, 16)]).is_err());
    }

    #[test]
    fn rejects_nonadvancing_and_wrong_binding() {
        let scope = ConversationId::new([1; 32]);
        let mut page = OrderedRecords {
            scope,
            token: [2; 32],
            after: -1,
            next: -1,
            complete: false,
            events: vec![],
        };
        assert!(validate_ordered_records(&page, scope, [2; 32], -1).is_err());
        page.next = 99;
        assert!(validate_ordered_records(&page, scope, [2; 32], -1).is_ok());
        assert!(validate_ordered_records(&page, scope, [3; 32], -1).is_err());
        assert!(validate_ordered_records(&page, scope, [2; 32], 99).is_err());
        page.complete = true;
        page.next = -2;
        assert!(validate_ordered_records(&page, scope, [2; 32], -1).is_err());
    }
}

#[cfg(test)]
mod account_delivery_tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
    };
    use std::sync::Arc;

    #[tokio::test]
    async fn account_dm_range_turns_deliver_without_collecting_fallback() {
        account_dm_range_fixture(false).await;
    }

    #[tokio::test]
    async fn account_dm_range_continuation_survives_interleaved_exact_custody() {
        account_dm_range_fixture(true).await;
    }

    async fn account_dm_range_fixture(interleave_custody: bool) {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let sender_account = Account::generate();
        let receiver_account = Account::generate();
        let ap = Announce::new_with_account(&a, &sender_account, "sender", 9);
        let bp = Announce::new_with_account(&b, &receiver_account, "receiver", 9);
        let (sender, _, _) =
            crate::node::test_support::node_with_files(dirs[0].path(), a, sender_account, &bp);
        let (receiver, _, _) =
            crate::node::test_support::node_with_files(dirs[1].path(), b, receiver_account, &ap);
        sender.cached_peer_snapshot_async().await.unwrap();
        receiver.cached_peer_snapshot_async().await.unwrap();
        sender
            .send_to_account(&receiver.account_id(), b"bounded account DM", None)
            .await
            .unwrap();
        let scope = crate::node::conversation::dm_conversation_id(
            &sender.identity.public(),
            &receiver.identity.public(),
        );
        let events = sender.log.lock().unwrap().events(&scope).unwrap();
        assert_eq!(events.len(), 1);
        let id = events[0].id;
        let (a, b) = tokio::io::duplex(256 * 1024);
        let server = Arc::clone(&receiver);
        let task = tokio::spawn(async move {
            let mut channel = SecureChannel::accept(b, &server.identity).await.unwrap();
            let store = server.serve_sync_store(channel.peer_identity());
            let mut service = Service::default();
            while let Ok(bytes) = channel.recv().await {
                if serve(&mut channel, &store, &mut service, &bytes)
                    .await
                    .unwrap()
                    .is_none()
                {
                    assert!(
                        matches!(decode(&bytes), Ok(SyncWire::DurableHaveRequest { .. })),
                        "account delivery must not fall back to collecting history"
                    );
                    serve_wire_bytes_paged(&mut channel, &store, &bytes)
                        .await
                        .unwrap();
                }
            }
            service.retire(&store);
        });
        let mut channel =
            SecureChannel::connect(a, &sender.identity, Some(&receiver.identity.public()))
                .await
                .unwrap();
        let store = sender.sync_store(channel.peer_identity());
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            for _ in 0..128 {
                match request(&mut channel, &store, scope).await? {
                    Turn::Complete(_) => return Ok::<(), SessionError>(()),
                    Turn::More(_) => {
                        if interleave_custody {
                            request_durable_have(&mut channel, scope, id).await?;
                        }
                        tokio::task::yield_now().await;
                    }
                    _ => panic!("one authorized message must fit the range budget"),
                }
            }
            panic!("bounded account delivery must finish its finite cut");
        })
        .await;
        drop(channel);
        task.await.unwrap();
        outcome.unwrap().unwrap();
        assert!(
            receiver.log.lock().unwrap().get(&id).unwrap().is_some(),
            "a completed two-way turn must transfer the sender's exact DM"
        );
    }
}

#[cfg(test)]
mod custody_readiness_tests {
    use super::*;
    use crate::eventlog::Event;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
    };

    #[tokio::test]
    async fn stale_range_token_does_not_qualify_unprepared_exact_custody() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        let conversation =
            crate::node::conversation::dm_conversation_id(&node.identity.public(), &peer.public());
        let event = Event::new(
            &peer,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![7],
        );
        let id = event.id;
        node.log.lock().unwrap().append_durable(event).unwrap();
        let store = node.serve_sync_store(&peer.public());
        let view = {
            let mut source = store.lock().unwrap();
            source.bind_session_peer(&peer.public());
            source.open_view(&conversation).unwrap()
        };
        // A token can outlive readiness when a retained range resumes work.
        // It certifies a previous range root, not the current preparation state.
        let mut state = Service {
            view: Some((conversation, view)),
            token: Some([7; 32]),
            ..Default::default()
        };
        let (a, b) = tokio::io::duplex(65536);
        let node_public = node.identity.public();
        let (client, server) = tokio::join!(
            SecureChannel::connect(a, &peer, Some(&node_public)),
            SecureChannel::accept(b, &node.identity),
        );
        let mut client = client.unwrap();
        let mut server = server.unwrap();
        let range_state = &mut state;
        let serving_store = &store;
        let (held, served) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(
                request_durable_have(&mut client, conversation, id),
                async move {
                    let bytes = server.recv().await?;
                    let mut recent = recent_history::Service::default();
                    serve_inbound_frame(
                        &mut server,
                        serving_store,
                        range_state,
                        &mut recent,
                        &bytes,
                    )
                    .await
                }
            )
        })
        .await
        .expect("exact custody must finish without draining the range service");
        served.expect("an old range token must not expose an unfinished selection");
        assert!(
            held.unwrap(),
            "fresh prepared authority must qualify the retained exact message"
        );
        assert!(
            state.view.is_some(),
            "independent custody must preserve range continuation ownership"
        );
        state.retire(&store);
    }
}
