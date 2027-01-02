//! Versioned session wire helpers and file protocol requests.
//!
//! This module owns encoding, decoding and request/response validation.
use super::*;

pub(in crate::node) fn encode(wire: &SyncWire) -> Result<Vec<u8>, SessionError> {
    legacy_wire::encode(wire).map_err(SessionError::Serialization)
}

pub(in crate::node) fn decode(bytes: &[u8]) -> Result<SyncWire, SessionError> {
    legacy_wire::decode(bytes).map_err(SessionError::Serialization)
}

/// The frozen fixint tag only selects candidate handlers. The selected protocol
/// still decodes the complete authenticated frame and rejects trailing data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InboundFrame {
    Fingerprint,
    DurableHave,
    HistoryRequest,
    SignedChunk,
    SignedChunkAvailability,
    Ordinary,
    Extension,
}

impl InboundFrame {
    pub(super) fn classify(bytes: &[u8]) -> Self {
        let Some(tag) = bytes.first_chunk::<4>() else {
            return Self::Extension;
        };
        match u32::from_le_bytes(*tag) {
            5 | 11 | 17 | 20 | 29 => Self::Fingerprint,
            7 => Self::DurableHave,
            0 | 12 | 18 | 21 | 30 => Self::HistoryRequest,
            tag if tag < ATTACHMENT_WIRE_BASE => Self::Ordinary,
            _ => match attachment_variant(bytes) {
                Some(0) => Self::SignedChunk,
                Some(2) => Self::SignedChunkAvailability,
                Some(_) => Self::Ordinary,
                None => Self::Extension,
            },
        }
    }
}

// These app-owned discriminants immediately follow the frozen legacy SDK tags.
const ATTACHMENT_WIRE_BASE: u32 = 32;

#[derive(Serialize, Deserialize)]
pub(in crate::node) enum AttachmentWire {
    SignedChunkRequest {
        file: ConversationId,
        author: crate::eventlog::Author,
        index: u32,
    },
    SignedChunkResponse {
        file: ConversationId,
        index: u32,
        event: Option<crate::eventlog::Event>,
    },
    SignedChunkAvailabilityRequest {
        file: ConversationId,
        author: crate::eventlog::Author,
        start: u32,
        count: u32,
    },
    SignedChunkAvailabilityResponse {
        file: ConversationId,
        start: u32,
        availability: Option<Vec<bool>>,
    },
    GroupFileReceiptRequest {
        file: ConversationId,
        manifest: EventId,
    },
    GroupFileReceiptResponse {
        file: ConversationId,
        manifest: EventId,
        control: Option<crate::eventlog::Event>,
        progress: Option<crate::node::FileProgress>,
    },
}

pub(in crate::node) fn encode_attachment(wire: &AttachmentWire) -> Result<Vec<u8>, SessionError> {
    let mut bytes = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .serialize(wire)
        .map_err(|error| SessionError::Serialization(error.to_string()))?;
    let tag = u32::from_le_bytes(bytes[..4].try_into().expect("serialized enum tag"));
    bytes[..4].copy_from_slice(&(ATTACHMENT_WIRE_BASE + tag).to_le_bytes());
    Ok(bytes)
}

pub(in crate::node) fn attachment_variant(bytes: &[u8]) -> Option<u32> {
    let tag = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?);
    tag.checked_sub(ATTACHMENT_WIRE_BASE)
        .filter(|variant| *variant < 6)
}

pub(in crate::node) fn decode_attachment(bytes: &[u8]) -> Result<AttachmentWire, SessionError> {
    let variant = attachment_variant(bytes)
        .filter(|_| bytes.len() <= MAX_PLAINTEXT)
        .ok_or(SessionError::UnexpectedMessage)?;
    let mut frame = bytes.to_vec();
    frame[..4].copy_from_slice(&variant.to_le_bytes());
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_PLAINTEXT as u64)
        .reject_trailing_bytes()
        .deserialize(&frame)
        .map_err(|error| SessionError::Serialization(error.to_string()))
}

/// A qualified exact storage claim over the authenticated channel, issued only
/// after the remote synchronizes its currently authorized durable store.
/// This is custody, never a recipient delivery receipt.
pub(in crate::node) async fn request_durable_have<IO>(
    channel: &mut SecureChannel<IO>,
    conversation: ConversationId,
    event_id: EventId,
) -> Result<bool, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    request_durable_have_observed(channel, conversation, event_id, || {}).await
}

/// Report local send completion only. A peer may still be processing the
/// request and no custody claim exists until its response is validated.
pub(in crate::node) async fn request_durable_have_observed<IO>(
    channel: &mut SecureChannel<IO>,
    conversation: ConversationId,
    event_id: EventId,
    sent: impl FnOnce(),
) -> Result<bool, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    send_durable_have(channel, conversation, event_id).await?;
    sent();
    receive_durable_have(channel, conversation, event_id).await
}

/// Each outstanding request must consume the corresponding reply in
/// order. Retire the connection on any partial exchange or mismatch.
pub(in crate::node) async fn send_durable_have<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    conversation: ConversationId,
    event_id: EventId,
) -> Result<(), SessionError> {
    channel
        .send(&encode(&SyncWire::DurableHaveRequest {
            conversation,
            event_id,
        })?)
        .await?;
    Ok(())
}

pub(in crate::node) async fn receive_durable_have<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    conversation: ConversationId,
    event_id: EventId,
) -> Result<bool, SessionError> {
    match decode(&channel.recv().await?)? {
        SyncWire::DurableHaveResponse {
            conversation: c,
            event_id: id,
            stored,
        } if c == conversation && id == event_id => Ok(stored),
        _ => Err(SessionError::UnexpectedMessage),
    }
}

#[cfg(test)]
pub(in crate::node) fn durable_have_query_for_test(
    bytes: &[u8],
) -> Option<(ConversationId, EventId)> {
    match decode(bytes).ok()? {
        SyncWire::DurableHaveRequest {
            conversation,
            event_id,
        } => Some((conversation, event_id)),
        _ => None,
    }
}

#[cfg(test)]
pub(in crate::node) fn durable_have_response_for_test(
    bytes: &[u8],
) -> Option<(ConversationId, EventId, bool)> {
    match decode(bytes).ok()? {
        SyncWire::DurableHaveResponse {
            conversation,
            event_id,
            stored,
        } => Some((conversation, event_id, stored)),
        _ => None,
    }
}

/// Pull one signed attachment block and pass it to the normal sync admission
/// path. The caller checks consent before the request and again before ingest.
pub(in crate::node) async fn request_signed_chunk<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    file: ConversationId,
    author: crate::eventlog::Author,
    index: u32,
) -> Result<Option<crate::eventlog::Event>, SessionError> {
    send_signed_chunk_request(channel, file, author, index).await?;
    read_signed_chunk_response(channel, file, author, index).await
}

pub(in crate::node) async fn send_signed_chunk_request<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    file: ConversationId,
    author: crate::eventlog::Author,
    index: u32,
) -> Result<(), SessionError> {
    channel
        .send(&encode_attachment(&AttachmentWire::SignedChunkRequest {
            file,
            author,
            index,
        })?)
        .await?;
    Ok(())
}

pub(in crate::node) async fn read_signed_chunk_response<IO: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<IO>,
    file: ConversationId,
    author: crate::eventlog::Author,
    index: u32,
) -> Result<Option<crate::eventlog::Event>, SessionError> {
    match decode_attachment(&channel.recv().await?)? {
        AttachmentWire::SignedChunkResponse {
            file: actual,
            index: returned,
            event,
        } if actual == file
            && returned == index
            && event.as_ref().is_none_or(|event| {
                event.conversation_id == file
                    && event.author == author
                    && event.kind == EventKind::Message
                    && event.seq == u64::from(index) + 1
            }) =>
        {
            Ok(event)
        }
        _ => Err(SessionError::UnexpectedMessage),
    }
}

pub(in crate::node) async fn request_signed_chunk_availability<
    IO: AsyncRead + AsyncWrite + Unpin,
>(
    channel: &mut SecureChannel<IO>,
    file: ConversationId,
    author: crate::eventlog::Author,
    start: u32,
    count: u32,
) -> Result<Option<Vec<bool>>, SessionError> {
    channel
        .send(&encode_attachment(
            &AttachmentWire::SignedChunkAvailabilityRequest {
                file,
                author,
                start,
                count,
            },
        )?)
        .await?;
    match decode_attachment(&channel.recv().await?)? {
        AttachmentWire::SignedChunkAvailabilityResponse {
            file: actual,
            start: returned,
            availability,
        } if actual == file
            && returned == start
            && availability
                .as_ref()
                .is_none_or(|page| page.len() == count as usize) =>
        {
            Ok(availability)
        }
        _ => Err(SessionError::UnexpectedMessage),
    }
}

/// Query a recipient after the manifest is durable and before a chunk is sent.
/// An older endpoint closes on this appended variant; the caller handles that
/// explicit compatibility fallback on a fresh connection.
pub(in crate::node) async fn request_file_consent<IO>(
    channel: &mut SecureChannel<IO>,
    file: ConversationId,
    manifest: EventId,
) -> Result<FileConsentStatus, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    channel
        .send(&encode(&SyncWire::FileConsentRequest { file, manifest })?)
        .await?;
    match decode(&channel.recv().await?)? {
        SyncWire::FileConsentResponse {
            file: got_file,
            manifest: got_manifest,
            status,
        } if got_file == file && got_manifest == manifest => Ok(status),
        _ => Err(SessionError::UnexpectedMessage),
    }
}

pub(in crate::node) async fn request_signed_file_consent<IO>(
    channel: &mut SecureChannel<IO>,
    file: ConversationId,
    manifest: EventId,
) -> Result<Option<crate::eventlog::Event>, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    channel
        .send(&encode(&SyncWire::SignedFileConsentRequest {
            file,
            manifest,
        })?)
        .await?;
    match decode(&channel.recv().await?)? {
        SyncWire::SignedFileConsentResponse {
            file: got_file,
            manifest: got_manifest,
            control,
        } if file == got_file && manifest == got_manifest => Ok(control),
        _ => Err(SessionError::UnexpectedMessage),
    }
}

pub(in crate::node) async fn request_group_file_receipt<IO>(
    channel: &mut SecureChannel<IO>,
    file: ConversationId,
    manifest: EventId,
) -> Result<
    (
        Option<crate::eventlog::Event>,
        Option<crate::node::FileProgress>,
    ),
    SessionError,
>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    channel
        .send(&encode_attachment(
            &AttachmentWire::GroupFileReceiptRequest { file, manifest },
        )?)
        .await?;
    match decode_attachment(&channel.recv().await?)? {
        AttachmentWire::GroupFileReceiptResponse {
            file: actual_file,
            manifest: actual_manifest,
            control,
            progress,
        } if file == actual_file && manifest == actual_manifest => Ok((control, progress)),
        _ => Err(SessionError::UnexpectedMessage),
    }
}

/// Offer only signed metadata for local reconstruction before ordinary consent.
pub(in crate::node) async fn request_sticker_file_consent<IO>(
    channel: &mut SecureChannel<IO>,
    file: ConversationId,
    manifest: EventId,
    headers: Vec<crate::eventlog::Event>,
) -> Result<Option<crate::eventlog::Event>, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    channel
        .send(&encode(&SyncWire::StickerFileConsentRequest {
            file,
            manifest,
            headers,
        })?)
        .await?;
    match decode(&channel.recv().await?)? {
        SyncWire::StickerFileConsentResponse {
            file: got_file,
            manifest: got_manifest,
            control,
        } if file == got_file && manifest == got_manifest => Ok(control),
        _ => Err(SessionError::UnexpectedMessage),
    }
}

/// Ask an authorized source for metadata, never an image or a public hash lookup.
pub(in crate::node) async fn request_sticker_file_proof<IO>(
    channel: &mut SecureChannel<IO>,
    file: ConversationId,
    manifest: EventId,
) -> Result<Option<Vec<crate::eventlog::Event>>, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    channel
        .send(&encode(&SyncWire::StickerFileProofRequest {
            file,
            manifest,
        })?)
        .await?;
    match decode(&channel.recv().await?)? {
        SyncWire::StickerFileProofResponse {
            file: got_file,
            manifest: got_manifest,
            headers,
        } if file == got_file && manifest == got_manifest => Ok(headers),
        _ => Err(SessionError::UnexpectedMessage),
    }
}

pub(in crate::node) const MAX_FILE_IDENTITIES: usize = legacy_round::MAX_FILE_IDENTITIES;

/// Optional exact-ID metadata, separately negotiated from attachment bytes/history.
pub(in crate::node) async fn request_file_message_identities<IO>(
    channel: &mut SecureChannel<IO>,
    requests: Vec<(ConversationId, EventId)>,
    offers: Vec<crate::eventlog::Event>,
) -> Result<Vec<crate::eventlog::Event>, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    if requests.len() > MAX_FILE_IDENTITIES || offers.len() > MAX_FILE_IDENTITIES {
        return Err(SessionError::UnexpectedMessage);
    }
    channel
        .send(&encode(&SyncWire::FileMessageIdentitiesRequest {
            requests,
            offers,
        })?)
        .await?;
    match decode(&channel.recv().await?)? {
        SyncWire::FileMessageIdentitiesResponse { bundles }
            if bundles.len() <= MAX_FILE_IDENTITIES =>
        {
            Ok(bundles)
        }
        _ => Err(SessionError::UnexpectedMessage),
    }
}

/// Stream a `have` id-set as chunk frames (always ≥1 frame, so the receiver gets an
/// explicit terminator even for an empty set). `wrap` selects `ReqHave` vs `RespHave`.
#[cfg(test)]
pub(in crate::node) async fn send_have<IO>(
    channel: &mut SecureChannel<IO>,
    conversation: ConversationId,
    have: &[EventId],
    wrap: fn(HaveChunk) -> SyncWire,
) -> Result<(), SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let chunks: Vec<&[EventId]> = if have.is_empty() {
        vec![&[][..]]
    } else {
        have.chunks(HAVE_IDS_PER_CHUNK).collect()
    };
    let last = chunks.len() - 1;
    for (i, chunk) in chunks.iter().enumerate() {
        let wire = wrap(HaveChunk {
            conversation,
            ids: chunk.to_vec(),
            more: i < last,
        });
        channel.send(&encode(&wire)?).await?;
    }
    Ok(())
}

/// Receive a streamed `have` id-set (chunk frames until `more == false`), accepting
/// only the expected variant (`want_req` → `ReqHave`, else `RespHave`). Bounded by
/// `MAX_HAVE_CHUNKS` so a peer can't stream forever.
#[cfg(test)]
pub(in crate::node) async fn recv_have(
    channel: &mut impl ReconciliationSession,
    want_req: bool,
    conversation: ConversationId,
) -> Result<Vec<EventId>, SessionError> {
    let sender = if want_req {
        legacy_round::HaveSender::Requester
    } else {
        legacy_round::HaveSender::Responder
    };
    receive_have(channel, HAVE_LIMITS, |bytes| {
        sender
            .decode(conversation, bytes)
            .map_err(SessionError::from)
    })
    .await
    .map_err(SessionError::from)
}

pub(in crate::node) const HAVE_LIMITS: HaveLimits = HaveLimits {
    ids_per_frame: HAVE_IDS_PER_CHUNK,
    frames: MAX_HAVE_CHUNKS,
    total_ids: MAX_HAVE_IDS_TOTAL,
};

impl From<HaveError<SessionError>> for SessionError {
    fn from(error: HaveError<SessionError>) -> Self {
        match error {
            HaveError::Exchange(error) => error,
            HaveError::Limit => Self::UnexpectedMessage,
            HaveError::Allocation => Self::ResourceUnavailable,
            HaveError::CountMismatch => crate::eventlog::LogError::CorruptFile(
                "network Have count disagrees with captured view".into(),
            )
            .into(),
        }
    }
}

#[cfg(test)]
pub(in crate::node) async fn recv_have_owned(
    channel: &mut impl ReconciliationSession,
    want_req: bool,
    conversation: ConversationId,
    budget: Option<&RemoteHaveBudget>,
    comparison: bool,
) -> Result<have_budget::ReceivedHave, SessionError> {
    // Never await admission: requester/responder endpoints may already be in
    // opposite network phases while holding other resources.
    let permit = budget.map(RemoteHaveBudget::try_admit).transpose()?;
    let ids = recv_have(channel, want_req, conversation).await?;
    if comparison {
        have_budget::ReceivedHave::from_vec_for_comparison(ids, permit, true)
    } else {
        have_budget::ReceivedHave::from_vec(ids, permit)
    }
}
