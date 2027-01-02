//! Consent-gated group attachments over the existing recipient-encrypted mailboxes.
use super::channel::{ChannelMembershipProjection, checkpoint::ChannelSource};
use super::file_consent::Decision;
use super::file_consent_store::{DecisionSnapshot, FileConsentStore};
use super::filebook::{CustodySettlement, DispatchCheck};
use super::{FileProgress, Node, ReceiveDecision, delivery_store::FileCard};
use crate::{
    discovery::Announce,
    eventlog::{ConversationId, Event, EventId, EventKind, LogError, repository::EventHeader},
    identity::device::PublicIdentity,
    postoffice::opaque::RelayMailbox,
    storage::database::WorkStamp,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry},
    sync::{Arc, Mutex, atomic::Ordering},
};

#[cfg(test)]
thread_local! { static AUTHORIZATION_PREPARE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

// These groups needed no projection repair when checked. The caller
// must independently cover every candidate with current DM permissions.
// Never store a membership decision, grant a route or renew on a hit.
pub(super) struct CoveredMailboxGroups {
    stamp: WorkStamp,
    checked: std::time::Instant,
    groups: Vec<ConversationId>,
}

impl CoveredMailboxGroups {
    fn current(&self, stamp: WorkStamp, now: std::time::Instant) -> bool {
        self.stamp.unchanged_since(&stamp)
            && now.saturating_duration_since(self.checked) < std::time::Duration::from_secs(300)
    }
}

#[cfg(test)]
#[test]
fn covered_mailbox_groups_expire_from_the_original_check() {
    let stamp = WorkStamp::default();
    let checked = std::time::Instant::now();
    let evidence = CoveredMailboxGroups {
        stamp,
        checked,
        groups: vec![ConversationId::new([1; 32])],
    };
    for seconds in [1, 299, 300, 301] {
        assert_eq!(
            evidence.current(stamp, checked + std::time::Duration::from_secs(seconds)),
            seconds < 300
        );
    }
}

/// Only the synchronous consent page owns these projections. Never attach
/// them to an upload attempt, which can survive a network wait.
#[derive(Default)]
pub(super) struct GroupOfferPage {
    projections: HashMap<ConversationId, (ChannelSource, ChannelMembershipProjection)>,
}

impl GroupOfferPage {
    /// Streaming discovery cannot look ahead past the next send. Keep the
    /// same four-projection ceiling as an eight-offer synchronous batch.
    pub(super) fn can_share(&self, channel: ConversationId) -> bool {
        self.projections.len() < 4 || self.projections.contains_key(&channel)
    }

    fn contains(&self, source: ChannelSource) -> bool {
        self.projections
            .get(&source.channel)
            .is_some_and(|(stored, _)| *stored == source)
    }

    fn projection(
        &mut self,
        source: ChannelSource,
        load: impl FnOnce() -> Result<ChannelMembershipProjection, LogError>,
    ) -> Result<&ChannelMembershipProjection, LogError> {
        let entry = match self.projections.entry(source.channel) {
            Entry::Vacant(slot) => slot.insert((source, load()?)),
            Entry::Occupied(slot) => {
                let current = slot.into_mut();
                if current.0 != source {
                    *current = (source, load()?);
                }
                current
            }
        };
        Ok(&entry.1)
    }
}

#[derive(Default)]
pub struct GroupAttachmentReceipts {
    pub entries: Vec<GroupAttachmentReceipt>,
    pub next: Option<[u8; 32]>,
}

impl GroupAttachmentReceipts {
    fn needs_direct_query(
        &self,
        key: [u8; 32],
        after: Option<[u8; 32]>,
        post_office: bool,
    ) -> bool {
        !post_office
            && after.is_none_or(|start| key > start)
            && self.next.is_none_or(|end| key <= end)
            && !self
                .entries
                .iter()
                .any(|entry| entry.completed && entry.device_key == key)
    }
}

#[test]
fn group_receipt_queries_skip_offices_and_respect_the_open_lower_cursor() {
    let page = GroupAttachmentReceipts {
        next: Some([3; 32]),
        ..Default::default()
    };
    let after = Some([1; 32]);
    assert!(!page.needs_direct_query([1; 32], after, false));
    assert!(page.needs_direct_query([2; 32], after, false));
    assert!(!page.needs_direct_query([2; 32], after, true));
    assert!(page.needs_direct_query([3; 32], after, false));
    assert!(!page.needs_direct_query([4; 32], after, false));
}

pub struct GroupAttachmentReceipt {
    device_key: [u8; 32],
    control_id: Option<EventId>,
    pub device_id: String,
    pub decision: ReceiveDecision,
    pub completed: bool,
    pub progress: Option<FileProgress>,
}

impl Node {
    /// Read the exact outgoing DM card. No roster queries, network probes or
    /// mailbox work. The outbox tracks payload retirement separately from the
    /// message receipt, even when the recipient has already seen the offer.
    pub fn private_attachment_receipts(
        &self,
        file: ConversationId,
        id: EventId,
        after: Option<[u8; 32]>,
    ) -> Result<GroupAttachmentReceipts, LogError> {
        const LIMIT: usize = 16;
        let own = self.account_id();
        let (conversation, total, mut devices) = {
            let delivery = self.delivery.lock().expect("delivery lock");
            let Some(card) = delivery.file_card(id).filter(|card| {
                card.file_conversation == file
                    && card.completion_binding.is_none()
                    && !delivery.file_erased(card.conversation, id)
                    && delivery.status_in(card.conversation, id).is_some()
            }) else {
                return Ok(GroupAttachmentReceipts::default());
            };
            let mut devices = BTreeMap::new();
            for destination in &card.destinations {
                let binding = &destination.binding;
                let key = binding.device.ed25519_pub;
                if binding.account.as_deref() == Some(own.as_str())
                    || binding.device == self.identity.public()
                    || after.is_some_and(|cursor| key <= cursor)
                {
                    continue;
                }
                devices.insert(
                    key,
                    (
                        binding.device.user_id(),
                        binding.event_id,
                        destination.active,
                    ),
                );
                if devices.len() > LIMIT + 1 {
                    devices.pop_last();
                }
            }
            (card.conversation, card.chunk_count, devices)
        };
        if self
            .recalls
            .lock()
            .expect("recalls mutex")
            .contains(conversation, id)?
        {
            return Ok(GroupAttachmentReceipts::default());
        }
        let next = if devices.len() > LIMIT {
            devices.pop_last();
            devices.last_key_value().map(|(key, _)| *key)
        } else {
            None
        };
        let mut entries = Vec::with_capacity(devices.len());
        for (device_key, (device_id, manifest, active)) in devices {
            let decision = if active {
                self.private_attachment_decision(id, manifest)?
                    .unwrap_or(ReceiveDecision::Pending)
            } else {
                ReceiveDecision::Accepted
            };
            let progress = if active && decision == ReceiveDecision::Accepted && total > 0 {
                self.outgoing_file_acks
                    .lock()
                    .expect("file progress lock")
                    .get(&(id, manifest))
                    .map(|done| FileProgress {
                        done: (*done).min(total),
                        total,
                    })
            } else {
                None
            };
            entries.push(GroupAttachmentReceipt {
                device_key,
                device_id,
                control_id: None,
                decision,
                completed: !active,
                progress,
            });
        }
        Ok(GroupAttachmentReceipts { entries, next })
    }

    /// A live read of the recipient's durable state for the original sender.
    /// It carries no completion authority and is never published through a relay.
    pub(in crate::node) fn direct_group_file_progress(
        &self,
        file: ConversationId,
        manifest: EventId,
        sender: &PublicIdentity,
    ) -> Result<Option<FileProgress>, LogError> {
        let Some((event, row)) = self.group_file_offer(file, manifest, sender)? else {
            return Ok(None);
        };
        if event.author.ed25519_pub() != &sender.ed25519_pub
            || self.attachment_consent_for_peer(file, manifest, sender)?
                != ReceiveDecision::Accepted
        {
            return Ok(None);
        }
        let Some(manifest) = super::files::validated_manifest(&row.plaintext) else {
            return Ok(None);
        };
        self.retained_attachment_progress(&manifest).map(Some)
    }

    fn authored_group_attachment(
        &self,
        file: ConversationId,
        manifest: EventId,
    ) -> Result<Option<ConversationId>, LogError> {
        let parent = self
            .files
            .lock()
            .expect("files lock")
            .authored_offer_parent(file, manifest, &self.identity.public().ed25519_pub)?;
        let Some(parent) = parent else {
            return Ok(None);
        };
        Ok(self
            .channel_checkpoints
            .has_local_channel_checkpoint(parent)?
            .then_some(parent))
    }

    /// Refresh a bounded device page using the existing encrypted consent request.
    /// A missing response preserves the last retained signed control.
    pub async fn refresh_group_attachment_receipts(
        &self,
        file: ConversationId,
        manifest: EventId,
        after: Option<[u8; 32]>,
        current: impl Fn() -> bool,
    ) -> Result<GroupAttachmentReceipts, LogError> {
        use futures_util::{StreamExt, stream};
        const DEVICES_PER_PAGE: usize = 16;
        const DIRECT_QUERIES: usize = 4;
        const DIRECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
        let Some(parent) = self.authored_group_attachment(file, manifest)? else {
            return Ok(GroupAttachmentReceipts::default());
        };
        let local = self.group_attachment_receipts(file, manifest, after)?;
        let chunks = self
            .files
            .lock()
            .expect("files lock")
            .manifest(file)?
            .map(|manifest| manifest.chunk_count());
        let mut routes = self.roster.lock().expect("roster lock").peers();
        routes.retain(|peer| {
            local.needs_direct_query(peer.public.ed25519_pub, after, peer.post_office)
        });
        {
            let channels = self.channels.lock().expect("channels lock");
            let Some(channel) = channels.state(&parent) else {
                return Ok(local);
            };
            routes.retain(|peer| {
                channel.members().contains(&peer.public)
                    && channel.is_accepted_member(&peer.public.user_id())
            });
        }
        routes.sort_unstable_by_key(|peer| peer.public.ed25519_pub);
        let more_routes = (routes.len() > DEVICES_PER_PAGE)
            .then(|| routes[DEVICES_PER_PAGE - 1].public.ed25519_pub);
        routes.truncate(DEVICES_PER_PAGE);
        let offer = AttemptOffer::default();
        let live = Mutex::new(BTreeMap::new());
        stream::iter(routes)
            .for_each_concurrent(DIRECT_QUERIES, |peer| {
                let offer = &offer;
                let current = &current;
                let live = &live;
                async move {
                    if !current()
                        || !matches!(
                            self.group_file_offer_with_attempt(
                                file,
                                manifest,
                                &peer.public,
                                Some(offer),
                                false,
                                None,
                            ),
                            Ok(Some(_))
                        )
                    {
                        return;
                    }
                    let _ = tokio::time::timeout(DIRECT_TIMEOUT, async {
                        let mut channel = self.privacy_sync_dial(peer.addr, &peer.public).await?;
                        let (control, progress) = match super::session::request_group_file_receipt(
                            &mut channel,
                            file,
                            manifest,
                        )
                        .await
                        {
                            Ok(reply) => reply,
                            Err(_) if current() => {
                                // Older peers close on the appended receipt request.
                                // Continue reading their signed milestones on a fresh session.
                                drop(channel);
                                channel = self.privacy_dial(peer.addr, &peer.public).await?;
                                (
                                    super::session::request_signed_file_consent(
                                        &mut channel,
                                        file,
                                        manifest,
                                    )
                                    .await?,
                                    None,
                                )
                            }
                            Err(error) => return Err(error),
                        };
                        if let Some(control) = control
                            && current()
                        {
                            self.accept_exact_group_file_consent(
                                &control,
                                &peer.public,
                                file,
                                manifest,
                            )?;
                            if let Some(progress) = progress.filter(|progress| {
                                Some(progress.total) == chunks && progress.done <= progress.total
                            }) {
                                live.lock()
                                    .expect("receipt samples lock")
                                    .insert(peer.public.ed25519_pub, (control.id, progress));
                            }
                        }
                        self.recycle_sync_channel(channel);
                        Ok::<_, super::session::SessionError>(())
                    })
                    .await;
                }
            })
            .await;
        let mut page = self.group_attachment_receipts(file, manifest, after)?;
        if let Some(cutoff) = more_routes
            && page.next.is_none_or(|next| cutoff < next)
        {
            page.entries.retain(|entry| entry.device_key <= cutoff);
            page.next = Some(cutoff);
        }
        let live = live.into_inner().expect("receipt samples lock");
        if !live.is_empty() && current() {
            for entry in &mut page.entries {
                if entry.decision == ReceiveDecision::Accepted
                    && !entry.completed
                    && let Some((sampled_control, sample)) = live.get(&entry.device_key)
                    && entry.control_id == Some(*sampled_control)
                {
                    entry.progress = Some(*sample);
                }
            }
        }
        Ok(page)
    }

    /// Read local signed milestones for the exact group card authored by this device.
    pub fn group_attachment_receipts(
        &self,
        file: ConversationId,
        manifest: EventId,
        after: Option<[u8; 32]>,
    ) -> Result<GroupAttachmentReceipts, LogError> {
        let sender = self.identity.public();
        if self.authored_group_attachment(file, manifest)?.is_none() {
            return Ok(GroupAttachmentReceipts::default());
        }
        let (decisions, next) = self
            .file_consent
            .lock()
            .expect("file consent lock")
            .received_decisions_page(manifest, after)?;
        let entries = decisions
            .into_iter()
            .filter(|row| row.decision.file == file && row.decision.sender == sender)
            .map(|row| {
                let decision = row.decision;
                GroupAttachmentReceipt {
                    control_id: Some(row.event),
                    device_key: decision.recipient.ed25519_pub,
                    device_id: decision.recipient.user_id(),
                    decision: decision.decision,
                    completed: decision.decision == ReceiveDecision::Accepted
                        && decision.completion.is_some(),
                    progress: None,
                }
            })
            .collect();
        Ok(GroupAttachmentReceipts { entries, next })
    }
}

type UploadKey = (EventId, [u8; 32]);
const MAX_GROUP_FILE_JOBS: usize = 10_000;
const MAX_GROUP_CUSTODY_TURN: std::time::Duration = std::time::Duration::from_secs(60);
const GROUP_FILE_RETRY_MIN: std::time::Duration = std::time::Duration::from_secs(3);
const MAX_AUTHORIZATION_VIEWS: usize = 4;
const AUTHORIZATION_REPAIR: std::time::Duration = std::time::Duration::from_secs(300);
type AuthorizationKey = ([u8; 32], [u8; 32], [u8; 32]);

struct RelayClaim<'a> {
    active: &'a Mutex<BTreeSet<[u8; 32]>>,
    author: [u8; 32],
}

impl<'a> RelayClaim<'a> {
    fn try_acquire(active: &'a Mutex<BTreeSet<[u8; 32]>>, author: [u8; 32]) -> Option<Self> {
        let inserted = active
            .lock()
            .expect("group relay claims lock")
            .insert(author);
        if !inserted {
            return None;
        }
        Some(Self { active, author })
    }
}

impl Drop for RelayClaim<'_> {
    fn drop(&mut self) {
        self.active
            .lock()
            .expect("group relay claims lock")
            .remove(&self.author);
    }
}

struct AuthorizationView {
    upload: super::privacy_sync::HistoryUpload,
    stamp: Option<super::privacy_sync::HistorySyncStamp>,
    ready: bool,
    repair_after: Option<std::time::Instant>,
    used: std::time::Instant,
}

// A missing decision permits encrypted custody. A decline or completion closes
// admission, while an explicit download request identifies a fresh dispatch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CustodyConsent {
    Closed,
    Offered,
    Requested(EventId),
}

impl CustodyConsent {
    fn demand(self) -> Option<EventId> {
        match self {
            Self::Requested(id) => Some(id),
            Self::Offered | Self::Closed => None,
        }
    }
}

enum GroupFileQueueProgress {
    Complete,
    Preparing,
    Cooling(std::time::Instant),
}

#[derive(Clone, Copy)]
enum AuthorizationProbe {
    Allowed,
    Denied,
    Preparing,
    Cooling(std::time::Instant),
}
impl AuthorizationProbe {
    fn ready(self) -> Result<bool, LogError> {
        match self {
            Self::Allowed => Ok(true),
            Self::Denied => Ok(false),
            Self::Preparing | Self::Cooling(_) => Err(LogError::StaleCursor),
        }
    }
}
#[derive(Default)]
struct AuthorizationAdvance {
    progressed: bool,
    completed: Option<AuthorizationKey>,
}

#[derive(Clone)]
struct GroupFileUpload {
    channel: ConversationId,
    waiting_dependency: bool,
    file: ConversationId,
    manifest: EventId,
    recipient: PublicIdentity,
    retry_after: Option<std::time::Instant>,
    retry_delay: std::time::Duration,
    // Exact receiver action captured by this dispatch, not current custody.
    demand: Option<EventId>,
    // Bounded by the existing job count. Cloned retry selections share only
    // exact local outgoing-membership evidence, never remote custody proof.
    authorization_stamp: Arc<Mutex<Option<super::privacy_sync::HistorySyncStamp>>>,
}

// Owned only by one active retry future, never by queued/cooling jobs.
#[derive(Clone)]
struct IntrinsicOffer {
    event: Event,
    row: super::received_log::ReceivedEntry,
    rewrite_revision: u64,
    file: ConversationId,
}
#[derive(Default)]
struct AttemptOffer {
    intrinsic: Mutex<Option<Arc<IntrinsicOffer>>>,
    chunks: std::sync::OnceLock<super::filebook::indexed::ChunkManifestProof>,
}

type GroupFileDiscoveryInput = ([u8; 32], bool, u64, u64);

type GroupOffer = (EventId, ConversationId);
type AdmissionSnapshot = Result<Option<CustodyConsent>, LogError>;

/// Synchronous scheduling hints only. Consume the transcript in its original
/// order even when the header query returns an unordered subset.
struct GroupFileDiscoveryPage {
    headers: Vec<EventHeader>,
    order: Vec<GroupOffer>,
    recipients: Vec<PublicIdentity>,
    decisions: std::vec::IntoIter<(GroupOffer, Vec<AdmissionSnapshot>)>,
}

impl GroupFileDiscoveryPage {
    fn header(&self, id: EventId) -> Option<&EventHeader> {
        self.headers.iter().find(|header| header.id == id)
    }

    fn admission(
        &mut self,
        node: &Node,
        offer: GroupOffer,
        channel: ConversationId,
        pending: &[PublicIdentity],
    ) -> Result<Vec<AdmissionSnapshot>, LogError> {
        if let Some((id, snapshots)) = self.decisions.next()
            && id == offer
            && self.recipients == pending
        {
            return Ok(snapshots);
        }
        // Different pending recipients or a skipped manifest invalidate the
        // remaining hints. Do not read ahead into a different group or a job
        // already owned by the retry queue.
        self.decisions = Default::default();
        let limit = FileConsentStore::ADMISSION_BATCH / pending.len();
        let author = node.identity.public();
        let offers = {
            let jobs = node
                .group_file_delivery
                .jobs
                .lock()
                .expect("group file jobs lock");
            self.order
                .iter()
                .copied()
                .skip_while(|id| *id != offer)
                .take(limit)
                .take_while(|&(id, _)| {
                    self.header(id).is_some_and(|header| {
                        header.kind == EventKind::FileManifest
                            && header.conversation == channel
                            && header.author.ed25519_pub() == &author.ed25519_pub
                            && (id == offer.0
                                || pending
                                    .iter()
                                    .all(|peer| !jobs.contains_key(&(id, peer.ed25519_pub))))
                    })
                })
                .collect::<Vec<_>>()
        };
        if offers.len() < 2 {
            return node.group_file_admission(&[offer], pending);
        }
        let mut decisions = node.group_file_admission(&offers, pending)?.into_iter();
        self.recipients.clear();
        self.recipients.extend_from_slice(pending);
        let mut next = || decisions.by_ref().take(pending.len()).collect();
        let first = next();
        self.decisions = offers
            .into_iter()
            .skip(1)
            .map(|id| (id, next()))
            .collect::<Vec<_>>()
            .into_iter();
        Ok(first)
    }
}

#[derive(Clone, Copy)]
struct DeferredGroupFileDiscovery {
    input: GroupFileDiscoveryInput,
    source: (u64, u64),
    at: std::time::Instant,
}

#[derive(Clone, Copy, Default)]
struct GroupFileScan {
    cursor: Option<i64>,
    source: Option<(u64, u64)>,
    input: Option<GroupFileDiscoveryInput>,
    deferred: Option<DeferredGroupFileDiscovery>,
    readiness: u64,
    repair_after: Option<std::time::Instant>,
    // Retained overflow recovery; only the serialized producer consumes it.
    rescan_requested: bool,
}

impl GroupFileScan {
    // Classify only a page actually read. Compare the retained inputs before
    // a reset, without consulting any storage or advancing the deadline.
    fn page_reason(
        self,
        input: GroupFileDiscoveryInput,
        source: (u64, u64),
    ) -> crate::storage::work_summary::GroupPageReason {
        use crate::storage::work_summary::GroupPageReason as Reason;
        if self.rescan_requested {
            return Reason::Overflow;
        }
        let (Some(old), Some(prior)) = (self.input, self.source) else {
            return Reason::First;
        };
        if old.2 != input.2 {
            Reason::Files
        } else if old.3 != input.3 {
            Reason::Policy
        } else if old.1 != input.1 {
            Reason::Sharing
        } else if old.0 != input.0 {
            Reason::Authority
        } else if prior.1 != source.1 || (self.repair_after.is_some() && prior != source) {
            Reason::Transcript
        } else if self.repair_after.is_some() {
            Reason::Repair
        } else if self.cursor.is_some() {
            Reason::Resume
        } else {
            Reason::Retry
        }
    }
}

#[derive(Default)]
pub(super) struct GroupFileDelivery {
    gate: tokio::sync::Mutex<()>,
    scan: Mutex<GroupFileScan>,
    cursor: Mutex<Option<UploadKey>>,
    jobs: Mutex<BTreeMap<UploadKey, GroupFileUpload>>,
    authorization: Mutex<BTreeMap<AuthorizationKey, AuthorizationView>>,
}

impl Node {
    pub(in crate::node) async fn serve_plain_channel_file_fetch(
        &self,
        channel: &mut crate::transport::SecureChannel<tokio::net::TcpStream>,
        manifest: &crate::file::AnyManifest,
        feedback: bool,
    ) -> Result<bool, super::session::SessionError> {
        use super::session::raw_file;
        let own = self.identity.public().ed25519_pub;
        if !manifest.uses_verified_ranges() {
            return Ok(false);
        }
        let file = manifest.file_conv();
        let recipient = channel.peer_identity().clone();
        let offers = self
            .files
            .lock()
            .expect("file book lock")
            .offers(Some(file), None);
        for offered in offers {
            let event = offered?.event;
            let Some(retained) =
                self.group_file_offer_with_attempt(file, event, &recipient, None, true, None)?
            else {
                continue;
            };
            let is_replica = retained.event.author.ed25519_pub() != &own;
            let sharing = || {
                !is_replica
                    || (!self.group_file_sharing_status().paused
                        && (!self.network_assistance().sharers_only
                            || self.certified_sibling(&recipient)
                            || self.channel_replica_declared(
                                retained.event.conversation_id,
                                &recipient.user_id(),
                            ))
                        && self
                            .plain_group_replica_current(
                                retained.event.conversation_id,
                                &self.identity.public(),
                            )
                            .unwrap_or(false))
            };
            if !sharing() {
                continue;
            }
            let job = GroupFileUpload {
                channel: retained.event.conversation_id,
                waiting_dependency: false,
                file,
                manifest: event,
                recipient: recipient.clone(),
                retry_after: None,
                retry_delay: GROUP_FILE_RETRY_MIN,
                demand: None,
                authorization_stamp: Arc::new(Mutex::new(None)),
            };
            let offer = AttemptOffer::default();
            match self.group_file_manifest_authorization(&job, Some(&offer), true)? {
                AuthorizationProbe::Allowed => {}
                AuthorizationProbe::Preparing => {
                    self.group_file_notify.notify_one();
                    continue;
                }
                AuthorizationProbe::Denied | AuthorizationProbe::Cooling(_) => continue,
            }
            let current = || {
                !self.runtime_work.is_closed()
                    && sharing()
                    && self
                        .group_file_manifest_authorization(&job, Some(&offer), true)
                        .and_then(AuthorizationProbe::ready)
                        .unwrap_or(false)
                    && self
                        .group_file_custody_consent(file, event, &recipient)
                        .is_ok_and(|consent| consent != CustodyConsent::Closed)
            };
            if !current() {
                continue;
            }
            let Some(_turn) = raw_file::FileTurn::try_acquire(
                &self.raw_send_claims,
                (file, recipient.ed25519_pub),
                super::delivery_runtime::MAX_FILE_TRANSFERS,
            ) else {
                return Ok(false);
            };
            let store = super::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone());
            let options = raw_file::ReplicaOptions {
                feedback,
                meter: (is_replica && !self.certified_sibling(&recipient))
                    .then_some(self.assistance_activity.files.as_ref()),
            };
            if let Ok((body, index)) = store.open_replica(manifest) {
                return raw_file::send_replica_with_feedback(
                    channel, manifest, &body, &index, None, options, current,
                )
                .await;
            }
            let Ok(partial) = store.open_partial(manifest) else {
                return Ok(false);
            };
            return raw_file::send_replica_with_feedback(
                channel,
                manifest,
                &partial.body,
                &partial.index,
                Some(&partial.available),
                options,
                current,
            )
            .await;
        }
        Ok(false)
    }

    /// Both device-local marks are committed in this profile. Read them in
    /// one snapshot on every grant and chunk check, including warm attempts.
    /// This exact event check does not resolve logical message aliases.
    #[track_caller]
    pub(in crate::node) fn file_offer_withdrawn(
        &self,
        host: ConversationId,
        manifest: EventId,
    ) -> Result<bool, LogError> {
        self.storage
            .database()
            .read(|c| Self::file_offer_withdrawn_on(c, host, manifest))
    }

    fn file_offer_withdrawn_on(
        c: &rusqlite::Connection,
        host: ConversationId,
        manifest: EventId,
    ) -> Result<bool, LogError> {
        Ok(c.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM transcript_suppression WHERE conversation=?1 AND id=?2)
                     OR EXISTS(SELECT 1 FROM recall_marks WHERE conversation=?1 AND target=?2)",
        )?
        .query_row(
            rusqlite::params![host.as_bytes().as_slice(), manifest.as_bytes().as_slice()],
            |row| row.get(0),
        )?)
    }

    // Keep local withdrawal and visibility on the same profile guard.
    // A withdrawn offer exits before decoding any channel state.
    fn visible_group_file_offer(
        &self,
        host: ConversationId,
        manifest: EventId,
        needs_projection: impl FnOnce(ChannelSource) -> bool,
    ) -> Result<Option<super::channel::checkpoint::VisibleLocalState>, LogError> {
        self.storage.database().read(|c| {
            if Self::file_offer_withdrawn_on(c, host, manifest)? {
                return Ok(None);
            }
            self.channel_checkpoints
                .visible_local_state_on(c, host, manifest, needs_projection)
        })
    }

    /// Authority is bound to this exact retained offer, never merely a shared group.
    pub(super) fn group_file_offer(
        &self,
        file: ConversationId,
        manifest: EventId,
        peer: &PublicIdentity,
    ) -> Result<Option<(Event, super::received_log::ReceivedEntry)>, LogError> {
        let scope = self
            .channel_checkpoints
            .file_offer_scope(&self.log.lock().expect("log lock"), &manifest)?;
        if !scope.is_some_and(|scope| scope.possible_group) {
            return Ok(None);
        }
        self.group_file_offer_on_page(file, manifest, peer, None)
    }

    pub(super) fn group_file_offer_in(
        &self,
        channel: ConversationId,
        file: ConversationId,
        manifest: EventId,
        peer: &PublicIdentity,
    ) -> Result<Option<(Event, super::received_log::ReceivedEntry)>, LogError> {
        let scope = self
            .channel_checkpoints
            .file_offer_scope_in(self.log.lock().expect("log lock").repository()?, channel)?;
        if !scope.possible_group {
            return Ok(None);
        }
        self.group_file_offer_on_page(file, manifest, peer, None)
    }

    /// The caller classified this parent as a possible group in this step.
    /// Always verify the exact retained offer and current membership below.
    pub(super) fn group_file_offer_on_page(
        &self,
        file: ConversationId,
        manifest: EventId,
        peer: &PublicIdentity,
        page: Option<&mut GroupOfferPage>,
    ) -> Result<Option<(Event, super::received_log::ReceivedEntry)>, LogError> {
        Ok(self
            .group_file_offer_with_attempt(file, manifest, peer, None, false, page)?
            .map(|offer| {
                let offer = Arc::unwrap_or_clone(offer);
                (offer.event, offer.row)
            }))
    }

    fn group_file_offer_with_attempt(
        &self,
        file: ConversationId,
        manifest: EventId,
        peer: &PublicIdentity,
        attempt: Option<&AttemptOffer>,
        allow_replica: bool,
        page: Option<&mut GroupOfferPage>,
    ) -> Result<Option<Arc<IntrinsicOffer>>, LogError> {
        if self.delivery_suspended.load(Ordering::Acquire) {
            return Ok(None);
        }
        let cached =
            attempt.and_then(|slot| slot.intrinsic.lock().expect("attempt offer lock").clone());
        let offer = if let Some(cached) = cached.filter(|cached| {
            cached.event.id == manifest
                && self
                    .received_files
                    .lock()
                    .expect("file rows lock")
                    .rewrite_revision()
                    == cached.rewrite_revision
        }) {
            // Retained existence remains live authority even when immutable
            // ciphertext, integrity and signature work were already validated.
            let present = self
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .header(&manifest)?;
            if !present.is_some_and(|header| {
                header.kind == EventKind::FileManifest
                    && header.conversation == cached.event.conversation_id
                    && header.author == cached.event.author
            }) {
                return Ok(None);
            }
            cached
        } else {
            let (row, rewrite_revision) = {
                let rows = self.received_files.lock().expect("file rows lock");
                (rows.entry(manifest)?, rows.rewrite_revision())
            };
            let Some(row) = row else {
                return Ok(None);
            };
            if super::files::validated_manifest(&row.plaintext)
                .is_none_or(|decoded| decoded.file_conv() != file)
                || self.recipient_expired(&row.plaintext, manifest, row.wall_clock)
            {
                return Ok(None);
            }
            let (event, authenticated_read) = {
                let log = self.log.lock().expect("log lock");
                (log.get(&manifest)?, log.repository().is_ok())
            };
            let Some(event) = event else {
                return Ok(None);
            };
            if event.kind != EventKind::FileManifest
                || event.conversation_id != row.conversation
                || event.author.user_id() != row.from
                // Indexed reads authenticate the exact body against its header.
                // Legacy replay trusts encrypted records, so preserve its explicit checks.
                || (!authenticated_read
                    && (!event.verify_integrity() || !event.verify_signature()))
            {
                return Ok(None);
            }
            let offer = Arc::new(IntrinsicOffer {
                event,
                row,
                rewrite_revision,
                file,
            });
            if let Some(slot) = attempt {
                *slot.intrinsic.lock().expect("attempt offer lock") = Some(offer.clone());
            }
            offer
        };
        let event = &offer.event;
        let row = &offer.row;
        if offer.file != file || self.recipient_expired(&row.plaintext, manifest, row.wall_clock) {
            return Ok(None);
        }
        if !allow_replica
            && event.author.ed25519_pub() != &self.identity.public().ed25519_pub
            && event.author.ed25519_pub() != &peer.ed25519_pub
        {
            return Ok(None);
        }
        {
            let store = self.delivery.lock().expect("delivery lock");
            if store.file_erased(row.conversation, manifest)
                || store.manifest_event_erased(manifest)
            {
                return Ok(None);
            }
        }
        let proof = self.historical_author(&peer.ed25519_pub);
        {
            // The checkpoint validates the exact signed canonical generation;
            // display membership may still precede an unapplied leave/transfer.
            let log = self.log.lock().expect("log lock");
            let proof = proof.filter(|proof| proof.public() == *peer);
            let Some(visible) =
                self.visible_group_file_offer(row.conversation, manifest, |source| {
                    proof.is_some() && !page.as_deref().is_some_and(|p| p.contains(source))
                })?
            else {
                return Ok(None);
            };
            let Some(proof) = proof else {
                return Ok(None);
            };
            let state = visible.state;
            let load = || {
                self.resolve_group_projection_with_log(&log, row.conversation, || {
                    let captured = visible.projection.ok_or(LogError::StaleCursor)?;
                    self.channel_checkpoints
                        .restore_visible_projection(captured)
                        .map(Some)
                })
            };
            let fresh;
            let projection = if let Some(page) = page {
                page.projection(visible.source, load)?
            } else {
                fresh = load()?;
                &fresh
            };
            if !self.channel_identity_is_current_in(&state, projection)
                || !state.is_accepted_member(&peer.user_id())
                || !state.members().contains(peer)
                || (state.owner_account_id().is_some()
                    && state.member_account_id(&peer.user_id()) != proof.account_id().as_deref())
            {
                return Ok(None);
            }
        }
        Ok(Some(offer))
    }

    fn check_covered_mailbox_group(
        &self,
        state: &crate::channel::ChannelState,
    ) -> Result<(), LogError> {
        let database = self.storage.database();
        let Some(stamp) = database.work_hint_stamp()? else {
            return self.channel_identity_is_current(state).map(|_| ());
        };
        let id = state.id();
        let checked = std::time::Instant::now();
        if self
            .covered_mailbox_groups
            .lock()
            .expect("covered mailbox groups")
            .as_ref()
            .is_some_and(|prior| prior.current(stamp, checked) && prior.groups.contains(&id))
        {
            return Ok(());
        }
        // No cache guard crosses a log or database operation. Errors, pending
        // repair and a concurrent source change cannot teach a quiet result.
        if self.channel_identity_is_current(state)?
            && database
                .work_hint_stamp()?
                .is_some_and(|after| stamp.unchanged_since(&after))
        {
            let mut cached = self
                .covered_mailbox_groups
                .lock()
                .expect("covered mailbox groups");
            if cached
                .as_ref()
                .is_none_or(|prior| !prior.current(stamp, checked))
            {
                *cached = Some(CoveredMailboxGroups {
                    stamp,
                    checked,
                    groups: Vec::new(),
                });
            }
            let groups = &mut cached.as_mut().expect("initialized").groups;
            if groups.len() < 64 && !groups.contains(&id) {
                groups.push(id);
            }
        }
        Ok(())
    }

    pub(super) fn group_mailbox_peers<'a>(
        &self,
        proofs: &[Announce],
        covered_by_dm: impl IntoIterator<Item = &'a PublicIdentity>,
    ) -> (Vec<Announce>, bool) {
        let mut pending = false;
        let selected = (|| -> Result<Vec<Announce>, LogError> {
            let me = self.identity.public();
            // Capture cheap candidate evidence before inspecting any group.
            // The later exact proof lookup and canonical checks retain authority.
            let mut known_devices: BTreeMap<_, _> = proofs
                .iter()
                .map(Announce::public)
                .filter(|peer| *peer != me)
                .map(|peer| ((peer.ed25519_pub, peer.x25519_pub), false))
                .collect();
            if known_devices.is_empty() {
                return Ok(Vec::new());
            }
            for peer in covered_by_dm {
                if let Some(covered) = known_devices.get_mut(&(peer.ed25519_pub, peer.x25519_pub)) {
                    *covered = true;
                }
            }
            let members = {
                let book = self.channels.lock().expect("channels lock");
                let mut members = Vec::new();
                for id in book.channel_ids() {
                    let Some(state) = book.state(&id) else {
                        continue;
                    };
                    let candidates = state.recipient_members_matching(|peer| {
                        known_devices.contains_key(&(peer.ed25519_pub, peer.x25519_pub))
                    });
                    if candidates.is_empty() {
                        continue;
                    }
                    let covered = candidates.iter().all(|peer| {
                        known_devices.get(&(peer.ed25519_pub, peer.x25519_pub)) == Some(&true)
                    });
                    let current = if covered {
                        self.check_covered_mailbox_group(state).map(|()| false)
                    } else {
                        self.channel_identity_is_current(state)
                    };
                    // The projection owner queues stale authority for repair.
                    // It cannot grant this group or invalidate unrelated groups.
                    match current {
                        Ok(true) => members.extend(candidates),
                        Ok(false) => {}
                        Err(LogError::StaleCursor) => pending = true,
                        Err(error) => return Err(error),
                    }
                }
                members
            };
            if members.is_empty() {
                return Ok(Vec::new());
            }
            // Mixed groups can still contain devices already covered by DM.
            let mut unresolved = HashMap::new();
            let mut peers = Vec::new();
            for peer in members {
                let key = (peer.ed25519_pub, peer.x25519_pub);
                if known_devices.remove(&key) == Some(false)
                    && let Some(proof) = self
                        .historical_author(&peer.ed25519_pub)
                        .filter(|proof| proof.public() == peer)
                {
                    unresolved.insert(key, ());
                    peers.push(proof);
                }
            }
            if !unresolved.is_empty() {
                // Resolve all exact device pairs in one bounded checkpoint pass.
                // A stale scope keeps the watch pending without discarding
                // devices already proven by another current group.
                use super::channel::checkpoint::MembershipQuery;
                match self.visit_shared_group_members(MembershipQuery::Remaining(&mut unresolved)) {
                    Ok(_) => {}
                    Err(LogError::StaleCursor) => pending = true,
                    Err(error) => return Err(error),
                }
                peers.retain(|proof| {
                    let peer = proof.public();
                    !unresolved.contains_key(&(peer.ed25519_pub, peer.x25519_pub))
                });
            }
            Ok(peers)
        })();
        match selected {
            Ok(peers) => (peers, pending),
            Err(error) => {
                log::warn!("Group mailbox discovery deferred after storage failure: {error}");
                (Vec::new(), true)
            }
        }
    }

    /// Reserve the same verified-save evidence as private files, without a DM receipt.
    pub(super) fn retain_group_file_completion(
        &self,
        event: &Event,
        row: &super::received_log::ReceivedEntry,
    ) -> Result<(), LogError> {
        let manifest = super::files::validated_manifest(&row.plaintext)
            .ok_or_else(|| LogError::Serialization("invalid group file manifest".into()))?;
        let Some(proof) = self.historical_author(event.author.ed25519_pub()) else {
            // Signed group history can be opened without observing its author's
            // discovery proof. Keep the card; reserve completion when proof arrives.
            return Ok(());
        };
        let file = FileCard::incoming(
            event,
            row,
            &manifest,
            super::delivery_store::FileCompletionBinding {
                source: proof.public(),
                certificate: proof.account_cert,
                owner_account: self.account_id(),
            },
        );
        self.delivery
            .lock()
            .expect("delivery lock")
            .retain_incoming_group_file(file)
    }

    // Scheduling evidence only; admission and every transfer still authorize now.
    // Capture owners separately, without retaining guards across another owner.
    fn group_file_discovery_input(&self) -> Result<GroupFileDiscoveryInput, LogError> {
        let projection = self.group_file_authority_revision()?;
        let paused = self.group_file_sharing_status().paused;
        // Opening a participant and every broad preference write publish
        // this watch. The durable decision counter also covers inbound files.
        let changes = *self.group_file_changes.borrow();
        Ok((projection, paused, changes.files, changes.policy))
    }

    /// Rebuild bounded work from the durable group rows, including older sends.
    fn refill_group_file_delivery(&self) -> Result<(), LogError> {
        {
            let mut scan = self
                .group_file_delivery
                .scan
                .lock()
                .expect("group file scan lock");
            // Consume due scheduling evidence before even reading the source:
            // a failed metadata read must not leave a zero-delay producer loop.
            if scan
                .deferred
                .is_some_and(|wait| std::time::Instant::now() >= wait.at)
            {
                scan.deferred = None;
            }
        }
        let input = self.group_file_discovery_input()?;
        let (mut scan, previous) = {
            let mut scan = self
                .group_file_delivery
                .scan
                .lock()
                .expect("group file scan lock");
            let previous = *scan;
            if scan.rescan_requested {
                scan.cursor = None;
                scan.source = None;
                scan.repair_after = None;
                scan.rescan_requested = false;
                scan.deferred = None;
            }
            (*scan, previous)
        };
        let page = {
            let rows = self.received_files.lock().expect("file rows lock");
            let source = (rows.revision(), rows.rewrite_revision());
            if scan.deferred.is_some_and(|wait| {
                wait.input == input && wait.source == source && std::time::Instant::now() < wait.at
            }) {
                return Ok(());
            }
            scan.deferred = None;
            if scan.input != Some(input)
                || scan.source.is_none_or(|old| old.1 != source.1)
                || (scan.repair_after.is_some() && scan.source != Some(source))
            {
                scan.cursor = None;
                scan.repair_after = None;
            }
            scan.source = Some(source);
            scan.input = Some(input);
            if scan
                .repair_after
                .is_some_and(|deadline| std::time::Instant::now() < deadline)
            {
                return Ok(());
            }
            // A full queue retains its discovery page; it must not certify EOF
            // or skip a recipient which could not yet be admitted.
            if self
                .group_file_delivery
                .jobs
                .lock()
                .expect("group file jobs lock")
                .len()
                >= MAX_GROUP_FILE_JOBS
            {
                return Ok(());
            }
            rows.authored_manifest_page(
                &self.user_id(),
                scan.cursor,
                super::transcript_repository::TranscriptPageLimit::default(),
            )?
        };
        crate::storage::work_summary::group_discovery_page(
            previous.page_reason(input, scan.source.expect("captured source")),
        );
        // Fetch only the next bounded set of scheduling hints. A failed
        // batch falls back to point reads in transcript order so a later
        // retired channel cannot strand the prefix. Never retain hints
        // across a full queue, suspension or the next repair turn.
        let candidates = page.rows.chunks(16).flat_map(|batch| {
            let mut hints = if batch.len() > 1 {
                let ids = batch.iter().map(|row| row.1).collect::<Vec<_>>();
                self.log
                    .lock()
                    .expect("log lock")
                    .repository()
                    .and_then(|repository| repository.headers_by_id(&ids))
                    .ok()
                    .map(|headers| GroupFileDiscoveryPage {
                        headers,
                        order: batch.iter().map(|row| (row.1, row.2)).collect(),
                        recipients: Vec::new(),
                        decisions: Default::default(),
                    })
            } else {
                None
            };
            batch.iter().map(move |&(ordinal, manifest, file)| {
                let result =
                    self.queue_group_file_delivery_progress(file, manifest, hints.as_mut());
                (ordinal, result)
            })
        });
        for (ordinal, progress) in candidates {
            let (error, cooling) = match progress {
                Ok(GroupFileQueueProgress::Complete) => (None, None),
                Ok(GroupFileQueueProgress::Preparing) => (Some(LogError::StaleCursor), None),
                Ok(GroupFileQueueProgress::Cooling(at)) => (Some(LogError::StaleCursor), Some(at)),
                Err(LogError::StaleCursor) => (
                    Some(LogError::StaleCursor),
                    Some(std::time::Instant::now() + std::time::Duration::from_secs(3)),
                ),
                Err(error) => (Some(error), None),
            };
            let full = self
                .group_file_delivery
                .jobs
                .lock()
                .expect("group file jobs lock")
                .len()
                >= MAX_GROUP_FILE_JOBS;
            if full || error.is_some() {
                #[cfg(test)]
                if cooling.is_some() {
                    self.trace_account_client(&self.identity.public(), || {
                        "group_file_discovery_deferred_before_publish".into()
                    });
                }
                let mut current = self
                    .group_file_delivery
                    .scan
                    .lock()
                    .expect("group file scan lock");
                // Retain the completed prefix, but retry this manifest.
                // A concurrent readiness publication owns any restart.
                if !current.rescan_requested && current.readiness == scan.readiness {
                    scan.repair_after = None;
                    scan.deferred = cooling.map(|at| DeferredGroupFileDiscovery {
                        input,
                        source: scan.source.expect("captured source"),
                        at,
                    });
                    *current = scan;
                }
                return error.map_or(Ok(()), Err);
            }
            scan.cursor = Some(ordinal);
        }
        scan.cursor = page.next;
        scan.repair_after = page
            .next
            .is_none()
            .then(|| std::time::Instant::now() + super::delivery_runtime::QUIET_REPAIR_INTERVAL);
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            "group_file_refill_before_publish".into()
        });
        // A completed page cannot acknowledge a concurrent semantic change.
        // Errors leave the old scan retryable rather than certifying quietness.
        let after = self.group_file_discovery_input()?;
        let source_after = {
            let rows = self.received_files.lock().expect("file rows lock");
            (rows.revision(), rows.rewrite_revision())
        };
        if after != input || scan.source != Some(source_after) {
            scan.cursor = None;
            scan.repair_after = None;
        }
        let mut current = self
            .group_file_delivery
            .scan
            .lock()
            .expect("group file scan lock");
        // A request rejected by a full active queue may arrive during the SQL
        // scan. Never overwrite its retained rescan with an older EOF.
        if !current.rescan_requested {
            if current.readiness != scan.readiness {
                scan.readiness = current.readiness;
                scan.cursor = None;
                scan.repair_after = None;
                scan.deferred = None;
            }
            *current = scan;
        }
        Ok(())
    }

    pub(super) fn queue_group_file_delivery(
        &self,
        file: ConversationId,
        manifest: EventId,
    ) -> Result<(), LogError> {
        match self.queue_group_file_delivery_progress(file, manifest, None)? {
            GroupFileQueueProgress::Complete => Ok(()),
            GroupFileQueueProgress::Preparing | GroupFileQueueProgress::Cooling(_) => {
                Err(LogError::StaleCursor)
            }
        }
    }

    // Read signed consent first and release its guard before consulting
    // the file book. Return each error at its transcript/recipient position.
    fn group_file_admission(
        &self,
        offers: &[GroupOffer],
        pending: &[PublicIdentity],
    ) -> Result<Vec<AdmissionSnapshot>, LogError> {
        let decisions: Vec<DecisionSnapshot> = {
            let store = self.file_consent.lock().expect("file consent lock");
            if let [(id, _)] = offers {
                store.admission_snapshots(*id, pending)?
            } else {
                let ids = offers.iter().map(|&(id, _)| id).collect::<Vec<_>>();
                store.admission_page(&ids, pending)?
            }
        };
        let mut results = Vec::with_capacity(decisions.len());
        let mut checks = Vec::new();
        let mut positions = Vec::new();
        for (i, decision) in decisions.into_iter().enumerate() {
            let (manifest, file) = offers[i / pending.len()];
            let recipient = &pending[i % pending.len()];
            let consent = decision.map(|d| self.classify_custody_consent(file, recipient, d));
            match consent {
                Ok(CustodyConsent::Closed) => results.push(Ok(None)),
                Err(error) => results.push(Err(error)),
                Ok(open) => {
                    positions.push(i);
                    checks.push(DispatchCheck {
                        file,
                        manifest,
                        recipient,
                        demand: open.demand(),
                    });
                    results.push(Ok(Some(open)));
                }
            }
        }
        if !checks.is_empty() {
            let files = self.files.lock().expect("files lock");
            match files.attachment_custody_page(&checks) {
                Ok(settled) => {
                    for (i, done) in positions.into_iter().zip(settled) {
                        if done {
                            results[i] = Ok(None);
                        }
                    }
                }
                // An error in a later row must not strand the prefix. Retry
                // point checks in scan order, without inferring any success.
                Err(_) if checks.len() > 1 => {
                    for (i, check) in positions.into_iter().zip(checks) {
                        match files.attachment_custody_settled(
                            check.file,
                            check.manifest,
                            check.recipient,
                            check.demand,
                        ) {
                            Ok(true) => results[i] = Ok(None),
                            Ok(false) => {}
                            Err(error) => results[i] = Err(error),
                        }
                    }
                }
                Err(error) => results[positions[0]] = Err(error),
            }
        }
        Ok(results)
    }

    fn queue_group_file_delivery_progress(
        &self,
        file: ConversationId,
        manifest: EventId,
        mut hints: Option<&mut GroupFileDiscoveryPage>,
    ) -> Result<GroupFileQueueProgress, LogError> {
        let metadata = if let Some(page) = hints.as_ref() {
            page.header(manifest)
                .map(|h| (h.kind, h.author, h.conversation))
        } else {
            let log = self.log.lock().expect("log lock");
            match log.repository() {
                Ok(repository) => repository
                    .header(&manifest)?
                    .map(|h| (h.kind, h.author, h.conversation)),
                Err(_) => log
                    .get(&manifest)?
                    .map(|e| (e.kind, e.author, e.conversation_id)),
            }
        };
        let Some((EventKind::FileManifest, author, channel)) = metadata else {
            return Ok(GroupFileQueueProgress::Complete);
        };
        if author.ed25519_pub() != &self.identity.public().ed25519_pub {
            return Ok(GroupFileQueueProgress::Complete);
        }
        let members = {
            let book = self.channels.lock().expect("channels lock");
            let Some(state) = book.state(&channel) else {
                return Ok(GroupFileQueueProgress::Complete);
            };
            state.recipient_members()
        };
        let mut authority_checked = false;
        // Share one authenticated manifest read across this admission pass.
        // Each recipient still checks live source, membership, consent and custody.
        let offer = AttemptOffer::default();
        let own = self.identity.public();
        for page in members.chunks(FileConsentStore::ADMISSION_BATCH) {
            // Never hold the job lock across storage or authorization. A queued
            // recipient has its own live retry checks and needs no scan read.
            let pending = {
                let jobs = self
                    .group_file_delivery
                    .jobs
                    .lock()
                    .expect("group file jobs lock");
                if jobs.len() >= MAX_GROUP_FILE_JOBS {
                    break;
                }
                page.iter()
                    .filter(|peer| {
                        **peer != own && !jobs.contains_key(&(manifest, peer.ed25519_pub))
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            };
            if pending.is_empty() {
                continue;
            }
            // A partly queued manifest cannot predict which recipients the
            // next one needs. A subset would be discarded and read twice.
            let snapshots = if members.len() <= FileConsentStore::ADMISSION_BATCH
                && pending.len() <= FileConsentStore::ADMISSION_BATCH / 2
                && pending.len() == page.iter().filter(|peer| **peer != own).count()
                && let Some(page) = hints.as_deref_mut()
            {
                page.admission(self, (manifest, file), channel, &pending)?
            } else {
                self.group_file_admission(&[(manifest, file)], &pending)?
            };
            for (recipient, snapshot) in pending.into_iter().zip(snapshots) {
                let key = (manifest, recipient.ed25519_pub);
                {
                    let jobs = self
                        .group_file_delivery
                        .jobs
                        .lock()
                        .expect("group file jobs lock");
                    if jobs.len() >= MAX_GROUP_FILE_JOBS {
                        return Ok(GroupFileQueueProgress::Complete);
                    }
                    if jobs.contains_key(&key) {
                        continue;
                    }
                }
                let Some(consent) = snapshot? else {
                    continue;
                };
                let demand = consent.demand();
                // Settled and already queued recipients need no new admission.
                // Hydrate the signed group only if this scan can actually enqueue.
                if !authority_checked {
                    if !self.has_group_file_custody_source(file, Some(&offer))? {
                        return Ok(GroupFileQueueProgress::Complete);
                    }
                    let book = self.channels.lock().expect("channels lock");
                    let Some(state) = book.state(&channel) else {
                        return Ok(GroupFileQueueProgress::Complete);
                    };
                    if !self.channel_identity_is_current(state)? {
                        return Ok(GroupFileQueueProgress::Complete);
                    }
                    authority_checked = true;
                }
                let job = GroupFileUpload {
                    channel,
                    waiting_dependency: false,
                    file,
                    manifest,
                    recipient,
                    retry_after: None,
                    retry_delay: GROUP_FILE_RETRY_MIN,
                    demand,
                    authorization_stamp: Arc::new(Mutex::new(None)),
                };
                // Source and recipient consent were checked for this admission pass.
                // Queued work rechecks both before it can open a network exchange.
                match self.group_file_manifest_authorization(&job, Some(&offer), false)? {
                    AuthorizationProbe::Allowed => {}
                    AuthorizationProbe::Denied => continue,
                    AuthorizationProbe::Preparing => return Ok(GroupFileQueueProgress::Preparing),
                    AuthorizationProbe::Cooling(at) => {
                        return Ok(GroupFileQueueProgress::Cooling(at));
                    }
                }
                let mut jobs = self
                    .group_file_delivery
                    .jobs
                    .lock()
                    .expect("group file jobs lock");
                if jobs.len() < MAX_GROUP_FILE_JOBS && !jobs.contains_key(&key) {
                    jobs.insert(key, job);
                    // A later recipient may still be pending. Publish this wake
                    // at insertion instead of losing it on that early return.
                    self.group_file_notify.notify_one();
                }
            }
        }
        Ok(GroupFileQueueProgress::Complete)
    }

    #[track_caller]
    fn group_file_custody_consent(
        &self,
        file: ConversationId,
        manifest: EventId,
        recipient: &PublicIdentity,
    ) -> Result<CustodyConsent, LogError> {
        let decision = self
            .file_consent
            .lock()
            .expect("file consent lock")
            .received_decision_snapshot_for(manifest, recipient)?;
        Ok(self.classify_custody_consent(file, recipient, decision))
    }

    fn classify_custody_consent(
        &self,
        file: ConversationId,
        recipient: &PublicIdentity,
        decision: Option<(EventId, Decision)>,
    ) -> CustodyConsent {
        match decision {
            None => CustodyConsent::Offered,
            Some((_, decision))
                if decision.file != file
                    || decision.sender != self.identity.public()
                    || decision.recipient != *recipient
                    || decision.completion.is_some() =>
            {
                CustodyConsent::Closed
            }
            Some((id, decision)) => match decision.decision {
                ReceiveDecision::Pending => CustodyConsent::Offered,
                ReceiveDecision::Accepted => CustodyConsent::Requested(id),
                ReceiveDecision::Declined => CustodyConsent::Closed,
            },
        }
    }

    /// A committed, authenticated receiver request is retained without entering
    /// file/history preparation or the network from the receiving callback.
    /// Returns whether the exact demand is queued, including replacements.
    pub(super) fn request_group_file_custody(
        &self,
        channel: ConversationId,
        file: ConversationId,
        manifest: EventId,
        recipient: &PublicIdentity,
        demand: EventId,
    ) -> bool {
        let key = (manifest, recipient.ed25519_pub);
        let mut jobs = self
            .group_file_delivery
            .jobs
            .lock()
            .expect("group file jobs lock");
        let admitted = jobs.contains_key(&key) || jobs.len() < MAX_GROUP_FILE_JOBS;
        if admitted {
            jobs.insert(
                key,
                GroupFileUpload {
                    channel,
                    waiting_dependency: false,
                    file,
                    manifest,
                    recipient: recipient.clone(),
                    retry_after: None,
                    retry_delay: GROUP_FILE_RETRY_MIN,
                    demand: Some(demand),
                    authorization_stamp: Arc::new(Mutex::new(None)),
                },
            );
            drop(jobs);
        } else {
            // The signed request is already durable. A retained scan wake is
            // sufficient recovery when bounded active admission is exhausted.
            drop(jobs);
            self.group_file_delivery
                .scan
                .lock()
                .expect("group file scan lock")
                .rescan_requested = true;
        }
        self.wake_group_file_discovery();
        self.group_file_notify.notify_one();
        admitted
    }

    /// Called after qualified HAVE. A missing offer leaves the retry owner in charge.
    fn settle_group_file_dispatch(
        &self,
        key: &UploadKey,
        job: &GroupFileUpload,
    ) -> Result<bool, LogError> {
        let settlement = self
            .files
            .lock()
            .expect("files lock")
            .settle_attachment_custody(job.file, job.manifest, &job.recipient, job.demand)?;
        if settlement == CustodySettlement::MissingOffer {
            return Ok(false);
        }
        self.retire_group_file_dispatch(key, job, settlement == CustodySettlement::Changed);
        Ok(true)
    }

    fn retire_group_file_dispatch(
        &self,
        key: &UploadKey,
        job: &GroupFileUpload,
        custody_changed: bool,
    ) {
        let mut jobs = self
            .group_file_delivery
            .jobs
            .lock()
            .expect("group file jobs lock");
        let matches = jobs.get(key).is_some_and(|current| {
            current.file == job.file
                && current.recipient == job.recipient
                && current.demand == job.demand
        });
        if matches {
            jobs.remove(key);
        }
        // The last queued recipient clears the card's pending flag even when
        // consent closed or a previous attempt already recorded acceptance.
        let changed =
            custody_changed || (matches && !Self::group_custody_pending_in(&jobs, job.manifest));
        drop(jobs);
        if changed {
            self.note_file_progress_change();
        }
    }

    fn group_custody_pending_in(
        jobs: &BTreeMap<UploadKey, GroupFileUpload>,
        manifest: EventId,
    ) -> bool {
        jobs.range((manifest, [0; 32])..=(manifest, [u8::MAX; 32]))
            .next()
            .is_some()
    }

    pub(super) fn group_custody_pending(&self, manifest: EventId) -> bool {
        let jobs = self
            .group_file_delivery
            .jobs
            .lock()
            .expect("group file jobs lock");
        Self::group_custody_pending_in(&jobs, manifest)
    }

    pub(super) fn group_file_work_pending(&self) -> bool {
        let (due, count) = {
            let jobs = self
                .group_file_delivery
                .jobs
                .lock()
                .expect("group file jobs lock");
            (
                jobs.values().any(|job| {
                    job.retry_after
                        .is_none_or(|deadline| std::time::Instant::now() >= deadline)
                }),
                jobs.len(),
            )
        };
        let scanning = {
            let scan = self
                .group_file_delivery
                .scan
                .lock()
                .expect("group file scan lock");
            count < MAX_GROUP_FILE_JOBS
                && scan.cursor.is_some()
                && scan
                    .deferred
                    .is_none_or(|wait| std::time::Instant::now() >= wait.at)
        };
        due || scanning
            || self
                .group_file_delivery
                .authorization
                .lock()
                .expect("group file authorization lock")
                .values()
                .any(|view| {
                    !view.ready
                        && view
                            .repair_after
                            .is_none_or(|at| at <= std::time::Instant::now())
                })
    }

    /// The existing producer owns the timer; cooled work retains its wake deadline.
    pub(super) fn group_file_retry_delay(&self) -> Option<std::time::Duration> {
        let now = std::time::Instant::now();
        let jobs = self
            .group_file_delivery
            .jobs
            .lock()
            .expect("group file jobs lock")
            .values()
            .filter_map(|job| job.retry_after)
            .filter(|deadline| *deadline > now)
            .map(|deadline| deadline.saturating_duration_since(now))
            .min();
        let discovery = self
            .group_file_delivery
            .scan
            .lock()
            .expect("group file scan lock")
            .deferred
            .map(|wait| wait.at.saturating_duration_since(now));
        let authorization = self
            .group_file_delivery
            .authorization
            .lock()
            .expect("group file authorization lock")
            .values()
            .filter_map(|view| view.repair_after)
            .filter(|at| *at > now)
            .map(|at| at.saturating_duration_since(now))
            .min();
        jobs.into_iter().chain(discovery).chain(authorization).min()
    }

    #[cfg(test)]
    pub(super) fn group_file_custody_ready_for_test(
        &self,
        channel: ConversationId,
        file: ConversationId,
        manifest: EventId,
        recipient: &PublicIdentity,
    ) -> Result<bool, LogError> {
        self.group_file_custody_allowed(&GroupFileUpload {
            channel,
            waiting_dependency: false,
            file,
            manifest,
            recipient: recipient.clone(),
            retry_after: None,
            retry_delay: GROUP_FILE_RETRY_MIN,
            demand: None,
            authorization_stamp: Arc::new(Mutex::new(None)),
        })
    }

    #[cfg(test)]
    fn group_file_custody_allowed(&self, job: &GroupFileUpload) -> Result<bool, LogError> {
        self.group_file_custody_with_attempt(job, None)
    }

    fn group_file_custody_with_attempt(
        &self,
        job: &GroupFileUpload,
        attempt: Option<&AttemptOffer>,
    ) -> Result<bool, LogError> {
        self.group_file_custody_probe(job, attempt)?.ready()
    }

    fn has_group_file_custody_source(
        &self,
        file: ConversationId,
        attempt: Option<&AttemptOffer>,
    ) -> Result<bool, LogError> {
        use super::filebook::indexed::CustodySource;
        let uncached = std::sync::OnceLock::new();
        let proof = attempt.map_or(&uncached, |offer| &offer.chunks);
        let source = self
            .files
            .lock()
            .expect("files lock")
            .custody_source(file, proof)?;
        let chunks = match source {
            None => return Ok(false),
            Some(CustodySource::Ranges(manifest)) => {
                return Ok(super::raw_receive_store::NodeRawReceiveStore::new(
                    self.storage.clone(),
                )
                .open_replica(&manifest)
                .is_ok());
            }
            Some(CustodySource::Chunks(chunks)) => chunks,
        };
        {
            // UI completeness can use a managed plaintext copy after signed
            // chunks are reclaimed. Custody exports only retained ciphertext;
            // its final confirmation also requires our original final header.
            let log = self.log.lock().expect("log lock");
            if log.count_kind(&file, EventKind::Message)? < u64::from(chunks)
                || !log
                    .repository()?
                    .authored_header(
                        &file,
                        crate::eventlog::Author::from_ed25519(self.identity.public().ed25519_pub),
                        u64::from(chunks),
                    )?
                    .is_some_and(|header| header.kind == EventKind::Message)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn group_file_custody_probe(
        &self,
        job: &GroupFileUpload,
        attempt: Option<&AttemptOffer>,
    ) -> Result<AuthorizationProbe, LogError> {
        if !self.has_group_file_custody_source(job.file, attempt)?
            || self.group_file_custody_consent(job.file, job.manifest, &job.recipient)?
                == CustodyConsent::Closed
        {
            return Ok(AuthorizationProbe::Denied);
        }
        self.group_file_manifest_authorization(job, attempt, false)
    }

    fn group_file_manifest_authorization(
        &self,
        job: &GroupFileUpload,
        attempt: Option<&AttemptOffer>,
        allow_replica: bool,
    ) -> Result<AuthorizationProbe, LogError> {
        let Some(offer) = self.group_file_offer_with_attempt(
            job.file,
            job.manifest,
            &job.recipient,
            attempt,
            allow_replica,
            None,
        )?
        else {
            return Ok(AuthorizationProbe::Denied);
        };
        let original = &offer.event;
        if (!allow_replica && original.author.ed25519_pub() != &self.identity.public().ed25519_pub)
            || self.expired_received_file(job.file)?
        {
            return Ok(AuthorizationProbe::Denied);
        }
        // A new member's grant cannot release a pre-invitation file. Reuse the
        // existing recipient projection for its exact signed manifest.
        let before = self
            .sync_store(&job.recipient)
            .lock()
            .expect("projection lock")
            .history_sync_stamp(&original.conversation_id)?;
        let qualified = before.as_ref().is_some_and(|stamp| {
            job.authorization_stamp
                .lock()
                .expect("group file qualification lock")
                .as_ref()
                == Some(stamp)
        });
        if !qualified {
            // Immutable job fields bind this slot to one exact manifest/file
            // and full recipient. A missing or changed version is never a hit.
            *job.authorization_stamp
                .lock()
                .expect("group file qualification lock") = None;
            match self.group_file_outgoing_probe(
                original.conversation_id,
                job.manifest,
                &job.recipient,
            )? {
                AuthorizationProbe::Allowed => {}
                other => return Ok(other),
            }
            let after = self
                .sync_store(&job.recipient)
                .lock()
                .expect("projection lock")
                .history_sync_stamp(&original.conversation_id)?;
            if before.is_some() && before == after {
                *job.authorization_stamp
                    .lock()
                    .expect("group file qualification lock") = before;
            }
        }
        Ok(AuthorizationProbe::Allowed)
    }

    #[cfg(test)]
    fn group_file_outgoing_contains(
        &self,
        channel: ConversationId,
        event: EventId,
        peer: &PublicIdentity,
    ) -> Result<bool, LogError> {
        self.group_file_outgoing_probe(channel, event, peer)?
            .ready()
    }

    fn group_file_outgoing_probe(
        &self,
        channel: ConversationId,
        event: EventId,
        peer: &PublicIdentity,
    ) -> Result<AuthorizationProbe, LogError> {
        let key = (*channel.as_bytes(), peer.ed25519_pub, peer.x25519_pub);
        // This owner holds only four leased SQL selections, never historical
        // event IDs or a cached positive grant. No guard crosses network work.
        let mut views = self
            .group_file_delivery
            .authorization
            .lock()
            .expect("group file authorization lock");
        // Every path takes the cache before constructing any scope's store.
        // A missing fifth scope must not discard another scope's unfinished
        // finite preparation. Spend one turn on that owner, then yield.
        if !views.contains_key(&key) && views.len() >= MAX_AUTHORIZATION_VIEWS {
            let oldest_ready = views
                .iter()
                .filter(|(_, view)| view.ready)
                .min_by_key(|(_, view)| view.used)
                .map(|(key, _)| *key);
            if let Some(oldest) = oldest_ready {
                views.remove(&oldest);
            } else {
                let advanced = self.advance_group_file_authorization_on(&mut views)?;
                let cooling = views
                    .values()
                    .all(|view| {
                        view.repair_after
                            .is_some_and(|at| at > std::time::Instant::now())
                    })
                    .then(|| views.values().filter_map(|view| view.repair_after).min())
                    .flatten();
                drop(views);
                if let Some(key) = advanced.completed {
                    self.publish_group_file_readiness(
                        ConversationId::new(key.0),
                        Some((key.1, key.2)),
                    );
                }
                return if advanced.progressed {
                    Ok(AuthorizationProbe::Preparing)
                } else if let Some(at) = cooling {
                    Ok(AuthorizationProbe::Cooling(at))
                } else {
                    Err(LogError::StaleCursor)
                };
            }
        }
        if let Some(at) = views.get(&key).and_then(|view| view.repair_after)
            && at > std::time::Instant::now()
        {
            return Ok(AuthorizationProbe::Cooling(at));
        }
        let owner = self.sync_store(peer);
        let store = owner.lock().expect("projection lock");
        let stamp = match store.history_sync_stamp(&channel) {
            Ok(stamp) => stamp,
            Err(error @ (LogError::StaleCursor | LogError::ConversationRetiring)) => {
                views.remove(&key);
                return Err(error);
            }
            Err(error) => {
                if let Some(view) = views.get_mut(&key) {
                    view.repair_after = Some(std::time::Instant::now() + AUTHORIZATION_REPAIR);
                }
                return Err(error);
            }
        };
        if let Some(view) = views.get(&key) {
            match store.validate_history_upload(&view.upload) {
                Ok(()) => {}
                Err(LogError::StaleCursor | LogError::ConversationRetiring) => {
                    views.remove(&key);
                }
                Err(error) => {
                    views
                        .get_mut(&key)
                        .expect("existing authorization view")
                        .repair_after = Some(std::time::Instant::now() + AUTHORIZATION_REPAIR);
                    return Err(error);
                }
            }
        }
        if let Some(view) = views.get_mut(&key)
            && view.ready
            && (stamp.is_none() || view.stamp != stamp)
        {
            // Ordinary appends extend the existing finite prepared prefix;
            // changed authority must reopen through the same selection owner.
            if store.resume_history_upload(&mut view.upload)? {
                view.stamp = stamp.clone();
                view.ready = false;
            } else {
                views.remove(&key);
            }
        }
        if let std::collections::btree_map::Entry::Vacant(entry) = views.entry(key) {
            entry.insert(AuthorizationView {
                upload: store.open_history_upload(&channel)?,
                stamp,
                ready: false,
                repair_after: None,
                used: std::time::Instant::now(),
            });
            // Once per admitted cold view, not once per Pending turn: this
            // wakes an idle worker without creating a self-notification loop.
            self.group_file_notify.notify_one();
        }
        let view = views.get_mut(&key).expect("installed authorization view");
        view.used = std::time::Instant::now();
        let before = view.upload.preparation_progress();
        let was_ready = view.ready;
        #[cfg(test)]
        AUTHORIZATION_PREPARE_CALLS.with(|calls| calls.set(calls.get() + 1));
        let step = store.prepare_history_upload_step(
            &view.upload,
            crate::eventlog::sync::network::PreparationBudget::default(),
        );
        let step = match step {
            Ok(step) => step,
            Err(error @ (LogError::StaleCursor | LogError::ConversationRetiring)) => {
                views.remove(&key);
                return Err(error);
            }
            Err(error) => {
                view.repair_after = Some(std::time::Instant::now() + AUTHORIZATION_REPAIR);
                return Err(error);
            }
        };
        view.repair_after = None;
        view.ready = step.ready;
        if !step.ready {
            let progressed = step.rows != 0
                || step.edges != 0
                || step.bytes != 0
                || before != view.upload.preparation_progress();
            return if progressed {
                Ok(AuthorizationProbe::Preparing)
            } else {
                Err(LogError::StaleCursor)
            };
        }
        let allowed = store.history_upload_contains(&view.upload, event)?;
        // A concurrent append may lie beyond this finite prefix. Positive
        // answers retain the owner's current control fences; an absent event
        // cannot become a final denial until the source observation catches up.
        if !allowed {
            let current = store.history_sync_stamp(&channel)?;
            if current.is_none() || view.stamp != current {
                return Err(LogError::StaleCursor);
            }
        }
        drop(store);
        drop(owner);
        drop(views);
        if !was_ready {
            self.publish_group_file_readiness(channel, Some((peer.ed25519_pub, peer.x25519_pub)));
        }
        Ok(if allowed {
            AuthorizationProbe::Allowed
        } else {
            AuthorizationProbe::Denied
        })
    }

    /// Advance even orphaned preparation through its existing exact authority
    /// owner. The caller holds the cache first; no store or guard spans awaits.
    fn advance_group_file_authorization_on(
        &self,
        views: &mut BTreeMap<AuthorizationKey, AuthorizationView>,
    ) -> Result<AuthorizationAdvance, LogError> {
        let Some(key) = views
            .iter()
            .filter(|(_, view)| {
                !view.ready
                    && view
                        .repair_after
                        .is_none_or(|at| at <= std::time::Instant::now())
            })
            .min_by_key(|(_, view)| view.used)
            .map(|(key, _)| *key)
        else {
            return Ok(AuthorizationAdvance::default());
        };
        let peer = PublicIdentity {
            ed25519_pub: key.1,
            x25519_pub: key.2,
        };
        let owner = self.sync_store(&peer);
        let store = owner.lock().expect("projection lock");
        let view = views
            .get_mut(&key)
            .expect("selected pending authorization view");
        let before = view.upload.preparation_progress();
        let result = store.validate_history_upload(&view.upload).and_then(|()| {
            #[cfg(test)]
            AUTHORIZATION_PREPARE_CALLS.with(|calls| calls.set(calls.get() + 1));
            store.prepare_history_upload_step(
                &view.upload,
                crate::eventlog::sync::network::PreparationBudget::default(),
            )
        });
        match result {
            Ok(step) => {
                let progressed = step.rows != 0
                    || step.edges != 0
                    || step.bytes != 0
                    || before != view.upload.preparation_progress();
                view.repair_after = None;
                view.ready = step.ready;
                view.used = std::time::Instant::now();
                Ok(AuthorizationAdvance {
                    progressed: progressed || step.ready,
                    completed: step.ready.then_some(key),
                })
            }
            Err(LogError::StaleCursor | LogError::ConversationRetiring) => {
                views.remove(&key);
                Ok(AuthorizationAdvance {
                    progressed: true,
                    completed: None,
                })
            }
            Err(error) => {
                view.repair_after = Some(std::time::Instant::now() + AUTHORIZATION_REPAIR);
                Err(error)
            }
        }
    }

    /// Scheduling hint only. Publication owners call after releasing their
    /// source guards; the next attempt independently checks current authority.
    fn wake_group_file_discovery(&self) {
        let mut scan = self
            .group_file_delivery
            .scan
            .lock()
            .expect("group file scan lock");
        scan.readiness = scan.readiness.wrapping_add(1);
        scan.deferred = None;
    }

    fn publish_group_file_readiness(
        &self,
        channel: ConversationId,
        peer: Option<([u8; 32], [u8; 32])>,
    ) {
        {
            let mut views = self
                .group_file_delivery
                .authorization
                .lock()
                .expect("group file authorization lock");
            for (key, view) in views.iter_mut() {
                if key.0 == *channel.as_bytes()
                    && peer.is_none_or(|(ed, x)| key.1 == ed && key.2 == x)
                {
                    view.repair_after = None;
                }
            }
        }
        self.wake_group_file_discovery();
        self.wake_group_file_dependency(channel, peer);
        // Retain publication even if an in-flight probe has not installed its
        // deferred marker and no job has yet been admitted.
        self.group_file_notify.notify_one();
    }

    pub(in crate::node) fn wake_group_file_checkpoint(&self, channel: ConversationId) {
        self.publish_group_file_readiness(channel, None);
    }
    fn wake_group_file_dependency(
        &self,
        channel: ConversationId,
        peer: Option<([u8; 32], [u8; 32])>,
    ) {
        let mut jobs = self
            .group_file_delivery
            .jobs
            .lock()
            .expect("group file jobs lock");
        for job in jobs.values_mut() {
            if job.channel == channel
                && job.waiting_dependency
                && peer.is_none_or(|(ed, x)| {
                    job.recipient.ed25519_pub == ed && job.recipient.x25519_pub == x
                })
            {
                job.waiting_dependency = false;
                job.retry_after = None;
            }
        }
    }

    fn group_file_custody_current(&self, job: &GroupFileUpload, offer: &AttemptOffer) -> bool {
        let current = match self.group_file_custody_with_attempt(job, Some(offer)) {
            Ok(current) => current,
            Err(LogError::StaleCursor) => false,
            Err(error) => {
                log::warn!("Group file custody deferred after storage failure: {error}");
                false
            }
        };
        #[cfg(test)]
        self.trace_account_client(&job.recipient, || {
            format!("group_file_custody_checked {current}")
        });
        current
    }

    /// One bounded pass; mailbox reconciliation resumes only missing signed chunks.
    pub(super) async fn retry_group_file_delivery(&self) {
        use futures_util::stream::{self, StreamExt};
        use std::ops::Bound::{Excluded, Unbounded};
        let Ok(_work) = self.group_file_delivery.gate.try_lock() else {
            return;
        };
        let preparation = {
            let mut views = self
                .group_file_delivery
                .authorization
                .lock()
                .expect("group file authorization lock");
            self.advance_group_file_authorization_on(&mut views)
        };
        match preparation {
            Ok(advanced) => {
                if let Some(key) = advanced.completed {
                    self.publish_group_file_readiness(
                        ConversationId::new(key.0),
                        Some((key.1, key.2)),
                    );
                }
            }
            Err(error) => {
                log::warn!("Group file authorization deferred after storage failure: {error}")
            }
        }
        // Pending refill must not prevent queued jobs from advancing the
        // same finite authorization owners and releasing admission slots.
        if let Err(error) = self.refill_group_file_delivery()
            && !matches!(error, LogError::StaleCursor)
        {
            log::warn!("Group file scan deferred after storage failure: {error}");
        }
        let after = *self
            .group_file_delivery
            .cursor
            .lock()
            .expect("group file cursor lock");
        let selected = {
            let jobs = self
                .group_file_delivery
                .jobs
                .lock()
                .expect("group file jobs lock");
            let start = after.map_or(Unbounded, Excluded);
            jobs.range((start, Unbounded))
                .chain(
                    jobs.iter()
                        .take_while(|(key, _)| after.is_some_and(|after| **key <= after)),
                )
                .filter(|(_, job)| {
                    job.retry_after
                        .is_none_or(|after| std::time::Instant::now() >= after)
                })
                .take(2)
                .map(|(key, job)| (*key, job.clone()))
                .collect::<Vec<_>>()
        };
        let Some((last, _)) = selected.last() else {
            return;
        };
        // Reserve the whole turn before launching so a slow first destination
        // cannot own the cursor or prevent another admitted recipient working.
        *self
            .group_file_delivery
            .cursor
            .lock()
            .expect("group file cursor lock") = Some(*last);
        // Share the existing two relay slots across destinations.
        let relays_per_job = 2 / selected.len();
        let active_relays = Mutex::new(BTreeSet::new());
        let work = stream::iter(selected).for_each_concurrent(2, |(key, job)| {
            let active_relays = &active_relays;
            async move {
                // Publish before any authorization/network await: cancellation,
                // unavailable relays and failures must retain bounded backoff.
                let retry_delay = {
                    let mut jobs = self.group_file_delivery.jobs.lock().expect("group file jobs lock");
                    let Some(pending) = jobs.get_mut(&key) else { return; };
                    if pending.recipient != job.recipient || pending.file != job.file
                        || pending.demand != job.demand { return; }
                    let delay = pending.retry_delay;
                    // Register before probing: a concurrent dependency publication
                    // can clear this deadline without losing its wake afterwards.
                    pending.waiting_dependency = true;
                    pending.retry_after = Some(std::time::Instant::now() + delay);
                    pending.retry_delay = (delay * 2).min(std::time::Duration::from_secs(60));
                    delay
                };
                let consent = match self.group_file_custody_consent(job.file, job.manifest, &job.recipient) {
                    Ok(consent) => consent,
                    Err(error) => { log::warn!("Group file demand observation deferred: {error}"); return; }
                };
                if consent == CustodyConsent::Closed {
                    self.retire_group_file_dispatch(&key, &job, false);
                    return;
                }
                let demand = consent.demand();
                {
                    let mut jobs = self.group_file_delivery.jobs.lock().expect("group file jobs lock");
                    let Some(pending) = jobs.get_mut(&key) else { return; };
                    if pending.recipient != job.recipient || pending.file != job.file
                        || pending.demand != job.demand { return; }
                    pending.demand = demand;
                }
                let job = GroupFileUpload { demand, ..job };
                let settled = self.files.lock().expect("files lock")
                    .attachment_custody_settled(job.file, job.manifest, &job.recipient, demand);
                match settled {
                    Ok(true) => { self.retire_group_file_dispatch(&key, &job, false); return; }
                    Ok(false) => {}
                    Err(error) => { log::warn!("Group file dispatch observation deferred: {error}"); return; }
                }
                #[cfg(test)]
                self.trace_account_client(&job.recipient, || "group_file_dependency_registered".into());
                let offer = AttemptOffer::default();
                let authorization = self.has_group_file_custody_source(job.file, Some(&offer)).and_then(|present| {
                    if present { self.group_file_manifest_authorization(&job, Some(&offer), false) }
                    else { Ok(AuthorizationProbe::Denied) }
                });
                let allowed = match authorization {
                    Ok(AuthorizationProbe::Allowed) => {
                        self.observe_mailbox_work(super::work_observation::reason::FILE_ALLOWED, None);
                        true
                    },
                    Ok(AuthorizationProbe::Denied) => false,
                    Ok(AuthorizationProbe::Cooling(at)) => {
                        // Serialize receipt installation with publication: a checkpoint
                        // which already cleared this hold must not be overwritten.
                        let views = self.group_file_delivery.authorization.lock().expect("group file authorization lock");
                        let scope = (*job.channel.as_bytes(), job.recipient.ed25519_pub, job.recipient.x25519_pub);
                        let held = views.get(&scope).map_or_else(
                            || views.len() == MAX_AUTHORIZATION_VIEWS
                                && views.values().all(|view| !view.ready && view.repair_after.is_some_and(|deadline| deadline >= at)),
                            |view| view.repair_after == Some(at),
                        );
                        if let Some(pending) = self.group_file_delivery.jobs.lock().expect("group file jobs lock").get_mut(&key)
                            .filter(|pending| pending.recipient == job.recipient && pending.file == job.file && pending.demand == job.demand) {
                            pending.waiting_dependency = held;
                            pending.retry_after = held.then_some(at);
                        }
                        return;
                    }
                    Ok(AuthorizationProbe::Preparing) => {
                        self.observe_mailbox_work(super::work_observation::reason::FILE_PREPARING, None);
                        if let Some(pending) = self.group_file_delivery.jobs.lock().expect("group file jobs lock").get_mut(&key)
                            .filter(|pending| pending.recipient == job.recipient && pending.file == job.file && pending.demand == job.demand) {
                            pending.waiting_dependency = false;
                            pending.retry_after = None;
                            pending.retry_delay = GROUP_FILE_RETRY_MIN;
                        }
                        return;
                    }
                    Err(LogError::StaleCursor) => {
                        self.observe_mailbox_work(super::work_observation::reason::FILE_WAITING, None);
                        return;
                    }
                    Err(error) => { log::warn!("Group file retry deferred after storage failure: {error}"); return; }
                };
                if let Some(pending) = self.group_file_delivery.jobs.lock().expect("group file jobs lock").get_mut(&key)
                    .filter(|pending| pending.recipient == job.recipient && pending.file == job.file && pending.demand == job.demand) {
                    pending.waiting_dependency = false;
                    // Readiness may have consumed the waiting deadline during
                    // the probe. Network work owns a fresh cancellation deadline.
                    if allowed {
                        pending.retry_after = Some(std::time::Instant::now() + retry_delay);
                    }
                }
                if !allowed {
                    self.retire_group_file_dispatch(&key, &job, false);
                    return;
                }
                let candidates = {
                    let roster = self.roster.lock().expect("roster lock");
                    self.post_office_candidates_for(&roster, &job.recipient)
                };
                let candidates = self.relay_candidate_batch("group-file:relays", candidates);
                let candidate_count = candidates.len();
                let payload = offer.intrinsic.lock().expect("group offer attempt lock").clone().and_then(|offer| {
                    let manifest = super::files::validated_manifest(&offer.row.plaintext)?;
                    Some((offer, manifest))
                });
                // Alternatives share one scheduler turn. PlainTcp can resume from
                // the relay's durable ranges after yielding the custody slot.
                let budget = payload.as_ref().map_or(
                    super::delivery_runtime::RELAY_EXCHANGE_TIMEOUT,
                    |(_, manifest)| {
                        if manifest.uses_verified_ranges() {
                            MAX_GROUP_CUSTODY_TURN
                        } else {
                            super::session::raw_file::legacy_exchange_timeout(manifest.chunk_count())
                                .min(MAX_GROUP_CUSTODY_TURN)
                        }
                    },
                );
                let deadline = tokio::time::Instant::now() + budget;
                let short = payload.as_ref().and_then(|(offer, manifest)| {
                    let (expiry, _) = crate::expiry::split(&offer.row.plaintext)?;
                    crate::postoffice::short_attachment_deadline(manifest.size(), offer.event.wall_clock, expiry)
                });
                let plain = payload.filter(|(_, manifest)| manifest.uses_verified_ranges());
                // Race route setup, then let just one alternative publish this
                // recipient's payload at a time.
                let payload_slot = tokio::sync::Semaphore::new(1);
                let acknowledged = std::sync::atomic::AtomicBool::new(false);
                let held = stream::iter(candidates.into_iter().enumerate())
                    .map(|(index, relay)| {
                        let job = &job;
                        let offer = &offer;
                        let plain = &plain;
                        let payload_slot = &payload_slot;
                        let acknowledged = &acknowledged;
                        async move {
                            let mut held = false;
                            let _ = tokio::time::timeout_at(
                                deadline,
                                async {
                                    if !self.relay_send_allowed(&relay.public)
                                        || !self.group_file_custody_current(job, offer)
                                    {
                                        return;
                                    }
                                    // A stalled authentication occupies the
                                    // peer's gate. Try another eligible relay
                                    // instead of queueing the second job there.
                                    let Some(_claim) = RelayClaim::try_acquire(active_relays, relay.public.ed25519_pub) else {
                                        return;
                                    };
                                    #[cfg(test)]
                                    self.trace_account_client(&job.recipient, || "group_file_relay_attempt".into());
                                    if plain.is_none()
                                        && self.encrypted_relay_backpressured(&relay, job.file).await
                                        && index + 1 < candidate_count
                                    {
                                        return;
                                    }
                                    let channel = if plain.is_some() {
                                        self.privacy_dial(relay.addr, &relay.public).await
                                    } else {
                                        self.privacy_sync_dial(relay.addr, &relay.public).await
                                    };
                                    let Ok(mut channel) = channel else {
                                        return;
                                    };
                                    let Ok(_payload) = payload_slot.acquire().await else {
                                        return;
                                    };
                                    if !self.relay_send_allowed(&relay.public)
                                        || !self.group_file_custody_current(job, offer)
                                    {
                                        return;
                                    }
                                    if let Some((intrinsic, manifest)) = plain {
                                        held = self.upload_plain_group_relay(
                                            &mut channel, job, offer, &relay, intrinsic, manifest,
                                        ).await.unwrap_or(false);
                                        return;
                                    }
                                    let mailbox = |federated: bool| {
                                        if let Some(expiry) = short {
                                            RelayMailbox::short_attachment(
                                                &self.identity, &job.recipient, (!federated).then_some(&relay.public),
                                                job.file, expiry,
                                            )
                                        } else if federated {
                                            RelayMailbox::federated(&self.identity, &job.recipient)
                                        } else {
                                            RelayMailbox::new(&self.identity, &job.recipient, &relay.public)
                                        }
                                    };
                                    if short.is_some_and(|expiry| expiry <= super::node::now_millis() / 1000) {
                                        return;
                                    }
                                    let publish_federated = self.bridge_directory_allowed();
                                    for federated in [false, true] {
                                        if federated && !publish_federated {
                                            break;
                                        }
                                        let Ok(mailbox) = mailbox(federated) else {
                                            return;
                                        };
                                        let mailbox_id = mailbox.id();
                                        let bridge = self.bridge_generation.load(Ordering::SeqCst);
                                        let mut progress =
                                            super::opaque_relay::OpaqueMailboxProgress::new_file_dispatch(
                                                &relay.public,
                                                &job.recipient,
                                                job.file,
                                                mailbox,
                                                None,
                                            );
                                        let current = || {
                                            self.group_file_custody_current(job, offer)
                                                && self.relay_send_allowed(&relay.public)
                                                && (!federated
                                                    || (self.bridge_directory_allowed()
                                                        && self.bridge_generation.load(Ordering::SeqCst) == bridge))
                                                && self
                                                    .roster
                                                    .lock()
                                                    .expect("roster lock")
                                                    .get(&relay.public.user_id())
                                                    .is_some_and(|peer| {
                                                        peer.post_office
                                                            && peer.public == relay.public
                                                    })
                                        };
                                        loop {
                                            let advanced = tokio::time::timeout(
                                                super::delivery_runtime::RELAY_EXCHANGE_TIMEOUT,
                                                self.advance_opaque_mailbox_if(
                                                    &mut channel,
                                                    &mut progress,
                                                    &current,
                                                ),
                                            ).await;
                                            if progress.acknowledged_new_upload() {
                                                acknowledged.store(true, Ordering::Relaxed);
                                            }
                                            match advanced {
                                                Ok(Ok(true)) => break,
                                                Ok(Ok(false)) => {}
                                                _ => return,
                                            }
                                            if !current() {
                                                return;
                                            }
                                        }
                                        // Chunk sequences are one-based and this job is
                                        // restricted to our original signed file. Resolve
                                        // its final header without hydrating every chunk.
                                        let final_chunk = (|| -> Result<Option<EventId>, LogError> {
                                            let Some(retention) = self.files.lock().expect("files lock")
                                                .retention_for(job.file)? else { return Ok(None); };
                                            Ok(self.log.lock().expect("log lock").repository()?
                                                .authored_header(
                                                    &job.file,
                                                    crate::eventlog::Author::from_ed25519(self.identity.public().ed25519_pub),
                                                    u64::from(retention.chunks),
                                                )?
                                                .filter(|header| header.kind == EventKind::Message)
                                                .map(|header| header.id))
                                        })();
                                        let final_chunk = match final_chunk {
                                            Ok(chunk) => chunk,
                                            Err(error) => { log::warn!("Group file completion deferred after storage failure: {error}"); return; }
                                        };
                                        let outer = if let Some(inner) = final_chunk {
                                            let resolved = self.resolve_opaque_confirmation(&mut progress, inner, &|| {
                                                current() && channel.io_admitted()
                                            }).await;
                                            if !current() || !channel.io_admitted() {
                                                return;
                                            }
                                            match resolved {
                                                Ok(outer) => outer,
                                                Err(_) => return,
                                            }
                                        } else {
                                            None
                                        };
                                        let Some(outer) = outer else { return; };
                                        if !matches!(
                                            super::session::request_durable_have(
                                                &mut channel,
                                                mailbox_id,
                                                outer
                                            )
                                            .await,
                                            Ok(true)
                                        ) || !current() {
                                            return;
                                        }
                                    }
                                    // A completed local scope cannot settle a dispatch
                                    // whose requested federated copy is still partial.
                                    held = true;
                                    self.recycle_sync_channel(channel);
                                },
                            )
                            .await;
                            held
                        }
                    })
                    .buffer_unordered(relays_per_job)
                    .any(std::future::ready)
                    .await;
                if held {
                    #[cfg(test)]
                    self.trace_account_client(&job.recipient, || "group_file_dispatch_before_settle".into());
                    match self.settle_group_file_dispatch(&key, &job) {
                        Ok(true) => return,
                        Ok(false) => {}
                        Err(error) => log::warn!("Group file dispatch settlement deferred: {error}"),
                    }
                }
                if let Some(pending) = self.group_file_delivery.jobs.lock()
                    .expect("group file jobs lock").get_mut(&key)
                    .filter(|pending| pending.file == job.file && pending.recipient == job.recipient
                        && pending.demand == job.demand)
                {
                    let delay = if acknowledged.load(Ordering::Relaxed) {
                        // A bounded transfer turn can end with unfinished work
                        // after the relay durably accepted new records.
                        pending.retry_delay = GROUP_FILE_RETRY_MIN;
                        GROUP_FILE_RETRY_MIN
                    } else {
                        retry_delay
                    };
                    pending.retry_after = Some(std::time::Instant::now() + delay);
                }
            }
        });
        // Each recipient owns its transfer turn. A shared shorter deadline
        // would cut through an independent recipient's custody confirmation.
        work.await;
    }

    async fn upload_plain_group_relay(
        &self,
        channel: &mut crate::transport::SecureChannel<tokio::net::TcpStream>,
        job: &GroupFileUpload,
        offer: &AttemptOffer,
        relay: &crate::discovery::PeerRecord,
        intrinsic: &IntrinsicOffer,
        manifest: &crate::file::AnyManifest,
    ) -> Result<bool, super::session::SessionError> {
        use super::session::{SessionError, raw_file};
        use mesh_talk_protocol::plain_custody::Frame;
        let current = || {
            self.relay_send_allowed(&relay.public)
                && self.group_file_custody_current(job, offer)
                && self
                    .roster
                    .lock()
                    .expect("roster lock")
                    .get(&relay.public.user_id())
                    .is_some_and(|peer| peer.post_office && peer.public == relay.public)
        };
        if !current() {
            return Ok(false);
        }
        let grant = raw_file::custody_grant(
            (&self.identity, &self.account),
            job.recipient.clone(),
            relay.public.clone(),
            job.file,
            &intrinsic.row.plaintext,
            intrinsic.event.wall_clock,
        )?;
        let (body, index) =
            super::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone())
                .open_replica(manifest)
                .map_err(|error| SessionError::Transport(error.into()))?;
        match raw_file::request_custody(channel, &Frame::Reserve(Box::new(grant))).await? {
            Frame::Held => Ok(current()),
            Frame::Admitted => {
                raw_file::send_from_replica(channel, manifest, &body, &index, current).await
            }
            Frame::Unavailable => {
                self.record_attachment_relay_notice(
                    job.file,
                    super::AttachmentRelayNotice::PlainCustodyUnavailable,
                );
                Ok(false)
            }
            _ => Ok(false),
        }
    }
}

#[cfg(test)]
#[path = "group_file_authorization_tests.rs"]
mod authorization_tests;
