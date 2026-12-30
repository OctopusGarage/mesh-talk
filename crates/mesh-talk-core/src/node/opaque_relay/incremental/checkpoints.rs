//! Optional signed transport hints on the existing encrypted profile.
use super::*;
use crate::storage::work_summary::{Activity, PublicationRejection, activity};
use bincode::Options;

#[cfg(test)]
thread_local! {
    static WRAPPER_HINT_ATTEMPTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static HINT_OPEN_ATTEMPTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn hint_key(mailbox: ConversationId, inner: EventId) -> Vec<u8> {
    let mut key = b"wrapper-v1".to_vec();
    key.extend_from_slice(mailbox.as_bytes());
    key.extend_from_slice(inner.as_bytes());
    key
}
fn semantic_key(account: &[u8; 32], mailbox: ConversationId, outer: EventId) -> Vec<u8> {
    let mut key = b"semantic-profile-v1".to_vec();
    key.extend_from_slice(account);
    key.extend_from_slice(mailbox.as_bytes());
    key.extend_from_slice(outer.as_bytes());
    key
}
fn consent_hint_key(account: &[u8; 32], mailbox: ConversationId, outer: EventId) -> Vec<u8> {
    let mut key = b"consent-v1".to_vec();
    key.extend_from_slice(account);
    key.extend_from_slice(mailbox.as_bytes());
    key.extend_from_slice(outer.as_bytes());
    key
}

fn bounded<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(16384)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .ok()
}

// Preserve the deployed signed receive cursor when upgrading its hint envelope.
#[derive(Deserialize)]
#[cfg_attr(test, derive(Serialize))]
struct PreviousReceipt {
    cursor: Option<MailboxCursor>,
    pending: Vec<EventId>,
    epoch: i64,
    source_floor: i64,
    runtime: [u8; 16],
    session_only: bool,
}

// The deployed pre-target encoding has an outgoing completion proof without pairs.
// Its receive cursor survives upgrade, but the older proof is not promoted.
#[derive(Deserialize)]
#[cfg_attr(test, derive(Serialize))]
struct PreviousCompletedUpload {
    local: HistorySyncStamp,
    remote: RemoteBinding,
    upper: i64,
    revision: i64,
}
#[derive(Deserialize)]
#[cfg_attr(test, derive(Serialize))]
struct PreviousCompletedReceipt {
    cursor: Option<MailboxCursor>,
    pending: Vec<EventId>,
    epoch: i64,
    source_floor: i64,
    runtime: [u8; 16],
    session_only: bool,
    completed: Option<PreviousCompletedUpload>,
}

// Exact immediately preceding envelope, including qualified outgoing targets.
#[derive(Deserialize)]
#[cfg_attr(test, derive(Serialize))]
struct PreviousTargetReceipt {
    cursor: Option<MailboxCursor>,
    pending: Vec<EventId>,
    epoch: i64,
    source_floor: i64,
    runtime: [u8; 16],
    session_only: bool,
    completed: Option<CompletedUpload>,
}

const DISPATCH_RECEIPT_MARKER: &[u8] = b"MTHP1";
const SPARSE_RECEIPT_MARKER: &[u8] = b"MTHP2";
// Distinct from every completed receipt. Old readers discard this optional
// signed hint and perform an ordinary selection. It has no target or cursor.
const INTERRUPTED_MARKER: &[u8] = b"MTIP1";

#[derive(Serialize, Deserialize)]
struct InterruptedDispatch {
    epoch: i64,
    source: i64,
    ranks: PriorDispatch,
}

impl InterruptedDispatch {
    fn qualifies(&self, mailbox: ConversationId, epoch: i64, source: i64) -> bool {
        let ranks = &self.ranks;
        (0..=epoch).contains(&self.epoch)
            && (0..=source).contains(&self.source)
            && ranks.remote.conversation == mailbox
            // A first write can create a mailbox. Only a subsequent delta
            // can bind its creation time across streams.
            && ranks.remote.first_seen.is_some()
            && ranks.remote.epoch >= 0
            && ranks.upper >= 0
            && ranks.revision >= 0
            && (ranks.dense.is_some() || ranks.sparse.is_some())
            && ranks.dense.is_none_or(|prefix| prefix.last >= 0)
            && ranks
                .sparse
                .as_ref()
                .is_none_or(|s| s.valid() && ranks.dense.is_none_or(|prefix| prefix.job == s.job))
    }
}
// A tagged, signed local hint. Older readers reject its non-Option tag
// and start an ordinary scan. Never change the wire cursor or old envelopes.
const SESSION_RECHECK_MARKER: &[u8] = b"MTRC1";

pub(super) struct LoadedReceipt {
    pub(super) legacy_prefix: Option<Box<[u8]>>,
    pub(super) receipt: Receipt,
    pub(super) prior_dispatch: Option<Box<PriorDispatch>>,
    pub(super) retained_origin: RetainedOrigin,
    pub(super) warm: bool,
}

fn loaded_receipt(receipt: Receipt) -> LoadedReceipt {
    let origin = match &receipt.cursor {
        None => RetainedOrigin::NoCursor,
        Some(cursor) if cursor.window.is_some() => RetainedOrigin::Resume,
        Some(_) => RetainedOrigin::Delta,
    };
    LoadedReceipt {
        legacy_prefix: None,
        receipt,
        prior_dispatch: None,
        retained_origin: origin,
        warm: true,
    }
}

fn can_track_session(receipt: &Receipt) -> bool {
    receipt.session_only
        && receipt.cursor.is_some()
        && receipt.pending.is_empty()
        && receipt.repair.is_none()
        && receipt.dispatched.is_none()
        && receipt.sparse.is_none()
        && receipt
            .completed
            .as_ref()
            .is_none_or(|proof| proof.targets.len() <= MAX_RESULTS)
}

fn receipt_bytes(receipt: &Receipt) -> bincode::Result<Vec<u8>> {
    if let SessionRechecks::Exact(ids) = &receipt.session_rechecks
        && can_track_session(receipt)
    {
        let mut bytes = SESSION_RECHECK_MARKER.to_vec();
        bincode::serialize_into(&mut bytes, &(receipt, ids))?;
        return Ok(bytes);
    }
    if let Some(sparse) = &receipt.sparse {
        let mut bytes = SPARSE_RECEIPT_MARKER.to_vec();
        bincode::serialize_into(&mut bytes, &(receipt, receipt.dispatched, sparse))?;
        return Ok(bytes);
    }
    if let Some(prefix) = receipt.dispatched {
        let mut bytes = DISPATCH_RECEIPT_MARKER.to_vec();
        bincode::serialize_into(&mut bytes, &(receipt, prefix))?;
        Ok(bytes)
    } else {
        bincode::serialize(receipt)
    }
}

fn receipt_body(bytes: &[u8]) -> Option<Receipt> {
    // Ordinary receipts keep their deployed encoding. Its leading Option tag
    // cannot collide with the ASCII marker on a dispatch-prefix envelope.
    if let Some(body) = bytes.strip_prefix(SESSION_RECHECK_MARKER) {
        let (mut receipt, ids): (Receipt, Vec<EventId>) = bounded(body)?;
        if !can_track_session(&receipt)
            || ids.is_empty()
            || ids.len() > MAX_SESSION_RECHECKS
            || ids.iter().enumerate().any(|(i, id)| ids[..i].contains(id))
        {
            return None;
        }
        receipt.session_rechecks = SessionRechecks::Exact(ids);
        return Some(receipt);
    }
    if let Some(body) = bytes.strip_prefix(SPARSE_RECEIPT_MARKER) {
        let (mut receipt, prefix, sparse): (Receipt, Option<DispatchedRanks>, SparseDispatch) =
            bounded(body)?;
        if !sparse.valid()
            || prefix.is_some_and(|p| p.job != sparse.job || p.last < 0)
            || receipt.completed.as_ref()?.targets.len() > MAX_RESULTS
            || receipt.session_only
            || receipt.cursor.is_some()
            || receipt.repair.is_some()
            || !receipt.pending.is_empty()
        {
            return None;
        }
        receipt.dispatched = prefix;
        receipt.sparse = Some(sparse);
        return Some(receipt);
    }
    if let Some(body) = bytes.strip_prefix(DISPATCH_RECEIPT_MARKER) {
        let (mut receipt, prefix): (Receipt, DispatchedRanks) = bounded(body)?;
        if prefix.last < 0
            || !receipt
                .completed
                .as_ref()
                .is_some_and(|proof| proof.targets.len() <= MAX_RESULTS)
        {
            return None;
        }
        receipt.dispatched = Some(prefix);
        return Some(receipt);
    }
    bounded::<Receipt>(bytes)
        .filter(|receipt| {
            receipt
                .completed
                .as_ref()
                .is_none_or(|proof| proof.targets.len() <= MAX_RESULTS)
        })
        .or_else(|| {
            let old: PreviousTargetReceipt = bounded(bytes)?;
            if old
                .completed
                .as_ref()
                .is_some_and(|proof| proof.targets.len() > MAX_RESULTS)
            {
                return None;
            }
            Some(Receipt {
                cursor: old.cursor,
                pending: old.pending,
                epoch: old.epoch,
                source_floor: old.source_floor,
                runtime: old.runtime,
                session_only: old.session_only,
                session_rechecks: SessionRechecks::None,
                completed: old.completed,
                sparse: None,
                dispatched: None,
                repair: None,
            })
        })
        .or_else(|| {
            let old: PreviousCompletedReceipt = bounded(bytes)?;
            // Read the obsolete proof only as its exact old encoding. It has
            // no selected-membership authority in the upgraded cache.
            if let Some(proof) = old.completed {
                let _ = (proof.local, proof.remote, proof.upper, proof.revision);
            }
            Some(Receipt {
                cursor: old.cursor,
                pending: old.pending,
                epoch: old.epoch,
                source_floor: old.source_floor,
                runtime: old.runtime,
                session_only: old.session_only,
                session_rechecks: SessionRechecks::None,
                completed: None,
                sparse: None,
                dispatched: None,
                repair: None,
            })
        })
        .or_else(|| {
            let old: PreviousReceipt = bounded(bytes)?;
            Some(Receipt {
                cursor: old.cursor,
                pending: old.pending,
                epoch: old.epoch,
                source_floor: old.source_floor,
                runtime: old.runtime,
                session_only: old.session_only,
                session_rechecks: SessionRechecks::None,
                completed: None,
                sparse: None,
                dispatched: None,
                repair: None,
            })
        })
}

fn validate_receipt(
    receipt: &Receipt,
    conv: ConversationId,
    epoch: i64,
    source: i64,
    runtime: [u8; 16],
) -> Result<(), PublicationRejection> {
    if receipt.epoch != epoch {
        return Err(PublicationRejection::Epoch);
    }
    if receipt.source_floor > source || receipt.source_floor < 0 {
        return Err(PublicationRejection::Source);
    }
    if receipt.session_only && receipt.runtime != runtime {
        return Err(PublicationRejection::Session);
    }
    let pages_valid = receipt.repair.as_ref().is_none_or(|repair| {
        let upper = repair
            .captured
            .window
            .unwrap_or((repair.captured.after, repair.captured.revision));
        let cursor_valid = |cursor: &MailboxCursor| {
            RemoteBinding::from(cursor) == RemoteBinding::from(&repair.captured)
                && cursor.after >= 0
                && cursor.after <= upper.0
                && cursor.window.is_none_or(|window| window == upper)
        };
        repair.local_epoch >= 0
            && repair.global_epoch.is_none_or(|epoch| epoch >= 0)
            && (!repair.active || receipt.pending.contains(&repair.owner))
            && cursor_valid(&repair.scan)
            && repair.page.as_ref().is_none_or(|page| {
                page.ids.len() <= 64
                    && page.next <= page.ids.len()
                    && cursor_valid(&page.cursor)
                    && page.complete == page.cursor.window.is_none()
            })
    });
    let valid = pages_valid
        && (receipt.repair.as_ref().is_none_or(|repair| {
            let c = &repair.captured;
            c.conversation == conv
                && c.after >= 0
                && c.epoch >= 0
                && c.revision >= 0
                && c.window
                    .is_none_or(|(upper, revision)| upper >= c.after && revision >= 0)
        }) && receipt.pending.len() <= MAX_PENDING
            && receipt.completed.as_ref().is_none_or(|completed| {
                completed.remote.conversation == conv
                    && completed.remote.epoch >= 0
                    && completed.upper >= 0
                    && completed.revision >= 0
            })
            && receipt.cursor.as_ref().is_none_or(|c| {
                c.conversation == conv && c.after >= 0 && c.epoch >= 0 && c.revision >= 0
            }));
    valid.then_some(()).ok_or(PublicationRejection::Shape)
}

fn checked_receipt(
    body: Option<Vec<u8>>,
    conv: ConversationId,
    epoch: i64,
    source: i64,
    runtime: [u8; 16],
) -> Result<Receipt, (PublicationRejection, Option<Box<PriorDispatch>>)> {
    let body = body.ok_or((PublicationRejection::Envelope, None))?;
    let mut receipt = receipt_body(&body).ok_or((PublicationRejection::Body, None))?;
    if receipt.runtime != runtime
        && let SessionRechecks::Exact(ids) = &mut receipt.session_rechecks
    {
        // Drop every volatile classification before checking the durable
        // remainder. Retry uses the existing claim, GET and admission path.
        // A reset from the relay discards the old IDs along with its cursor.
        receipt.session_rechecks = SessionRechecks::RestartPending(std::mem::take(ids));
        receipt.session_only = false;
    }
    let Err(reason) = validate_receipt(&receipt, conv, epoch, source, runtime) else {
        return Ok(receipt);
    };
    // Epoch is the first check. Recheck all other fences before extracting
    // rank evidence from a signed, completed send-only receipt.
    let prior = if receipt.epoch >= 0
        && receipt.epoch < epoch
        && !receipt.session_only
        && receipt.cursor.is_none()
        && receipt.pending.is_empty()
        && receipt.repair.is_none()
        && (receipt.dispatched.is_some() || receipt.sparse.is_some())
        && validate_receipt(&receipt, conv, receipt.epoch, source, runtime).is_ok()
    {
        receipt.completed.map(|proof| {
            Box::new(PriorDispatch {
                remote: proof.remote,
                upper: proof.upper,
                revision: proof.revision,
                dense: receipt.dispatched,
                sparse: receipt.sparse,
            })
        })
    } else {
        None
    };
    Err((reason, prior))
}

impl Node {
    /// Probe the exact outer event once on an ordinary miss. Release the
    /// cache guard before either authority check or a deferred consent read.
    pub(super) fn semantic_transport_seen(
        &self,
        mailbox: ConversationId,
        outer: EventId,
        peer: &PublicIdentity,
    ) -> Result<bool, LogError> {
        let account = self.account.public().ed25519_pub;
        let keys = [
            semantic_key(&account, mailbox, outer),
            consent_hint_key(&account, mailbox, outer),
        ];
        let values = {
            let cache = self.opaque_receive_cache.lock().expect("opaque cache");
            cache.get_semantic_hints(&keys).unwrap_or_else(|_| {
                // A malformed sibling must not hide a usable Profile.
                vec![cache.get_wrapper_hint(&keys[0]).ok().flatten()]
            })
        };
        if self.current_semantic_profile(&keys[0], values[0].as_deref())? {
            return Ok(true);
        }
        match values.get(1) {
            Some(consent) => self.current_consent_transport(&keys[1], consent.as_deref(), peer),
            None => self.consent_transport_seen(mailbox, outer, peer),
        }
    }

    pub(in crate::node::opaque_relay) fn consent_transport_seen(
        &self,
        mailbox: ConversationId,
        outer: EventId,
        peer: &PublicIdentity,
    ) -> Result<bool, LogError> {
        let key = consent_hint_key(&self.account.public().ed25519_pub, mailbox, outer);
        let bytes = self
            .opaque_receive_cache
            .lock()
            .expect("opaque cache")
            .get_wrapper_hint(&key)
            .ok()
            .flatten();
        self.current_consent_transport(&key, bytes.as_deref(), peer)
    }

    fn current_consent_transport(
        &self,
        key: &[u8],
        bytes: Option<&[u8]>,
        peer: &PublicIdentity,
    ) -> Result<bool, LogError> {
        let Some(body) = bytes.and_then(|bytes| self.open_mailbox_hint(key, bytes)) else {
            return Ok(false);
        };
        let Some((manifest, inner, own, epoch)) = bounded::<([u8; 32], [u8; 32], bool, i64)>(&body)
        else {
            return Ok(false);
        };
        if !self
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .semantic_hint_epoch_matches(epoch)?
        {
            return Ok(false);
        }
        self.consent_revision_matches(EventId::new(manifest), EventId::new(inner), own, peer)
    }

    fn consent_revision_matches(
        &self,
        manifest: EventId,
        inner: EventId,
        own: bool,
        peer: &PublicIdentity,
    ) -> Result<bool, LogError> {
        // A group manifest has independent signed decisions for each device.
        // The mailbox peer signed an incoming decision. Even a local echo must
        // cross the storage and account fences before it can be skipped.
        let local = own.then(|| self.identity.public());
        let current = self
            .file_consent
            .lock()
            .expect("file consent lock")
            .received_decision_snapshot_for(manifest, local.as_ref().unwrap_or(peer))?;
        Ok(own || current.is_some_and(|(id, _)| id == inner))
    }

    pub(in crate::node::opaque_relay) fn remember_consent_transport(
        &self,
        mailbox: ConversationId,
        outer: EventId,
        event: &Event,
        peer: &PublicIdentity,
    ) -> Result<(), LogError> {
        let Some(payload) = crate::node::file_consent::Decision::open(event) else {
            return Ok(());
        };
        // Decision::open proves sender != recipient. Full recipient equality
        // therefore proves this node can never apply its own echoed decision.
        let own = payload.recipient == self.identity.public();
        if (!own && payload.recipient != *peer)
            || !self.consent_revision_matches(payload.manifest, event.id, own, peer)?
        {
            return Ok(());
        }
        let epoch = self
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .receive_repair_revision()?;
        let key = consent_hint_key(&self.account.public().ed25519_pub, mailbox, outer);
        let body = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(&(
                *payload.manifest.as_bytes(),
                *event.id.as_bytes(),
                own,
                epoch,
            ))
            .map_err(|error| LogError::Serialization(error.to_string()))?;
        if let Some(value) = self.seal_mailbox_hint(&key, body)
            && let Err(error) = self
                .opaque_receive_cache
                .lock()
                .expect("opaque cache")
                .put_wrapper_hint(&key, &value)
        {
            log::debug!("consent transport hint unavailable: {error}");
        }
        Ok(())
    }

    /// A signed classification hint is transport evidence only. Its exact
    /// presentation fact and account owner remain authoritative at every hit.
    #[cfg(test)]
    pub(in crate::node::opaque_relay) fn semantic_profile_seen(
        &self,
        mailbox: ConversationId,
        outer: EventId,
    ) -> Result<bool, LogError> {
        let key = semantic_key(&self.account.public().ed25519_pub, mailbox, outer);
        let bytes = {
            self.opaque_receive_cache
                .lock()
                .expect("opaque cache")
                .get_wrapper_hint(&key)
                .ok()
                .flatten()
        };
        self.current_semantic_profile(&key, bytes.as_deref())
    }

    fn current_semantic_profile(&self, key: &[u8], bytes: Option<&[u8]>) -> Result<bool, LogError> {
        let Some(body) = bytes.and_then(|bytes| self.open_mailbox_hint(key, bytes)) else {
            return Ok(false);
        };
        let Some((inner, own, epoch)) = bounded::<([u8; 32], bool, i64)>(&body) else {
            return Ok(false);
        };
        if !self
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .semantic_hint_epoch_matches(epoch)?
        {
            return Ok(false);
        }
        let work = self
            .profile_receive_work
            .lock()
            .expect("profile receive work");
        if own {
            work.check_local_echo_owner()?;
            return Ok(true);
        }
        work.processed(EventId::new(inner))
    }

    pub(in crate::node::opaque_relay) fn remember_semantic_profile(
        &self,
        mailbox: ConversationId,
        outer: EventId,
        inner: EventId,
        own: bool,
    ) -> Result<(), LogError> {
        let epoch = self
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .receive_repair_revision()?;
        let key = semantic_key(&self.account.public().ed25519_pub, mailbox, outer);
        let body = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(&(*inner.as_bytes(), own, epoch))
            .map_err(|error| LogError::Serialization(error.to_string()))?;
        if let Some(value) = self.seal_mailbox_hint(&key, body)
            && let Err(error) = self
                .opaque_receive_cache
                .lock()
                .expect("opaque cache")
                .put_wrapper_hint(&key, &value)
        {
            log::debug!("semantic Profile hint unavailable: {error}");
        }
        Ok(())
    }

    pub(super) fn seal_mailbox_hint(&self, key: &[u8], body: Vec<u8>) -> Option<Vec<u8>> {
        let mut message = b"MeshTalkMailboxHintV1\0".to_vec();
        message.extend_from_slice(key);
        message.extend_from_slice(&body);
        let signature = self.identity.sign(&message).to_vec();
        bincode::serialize(&Sealed { body, signature }).ok()
    }
    pub(super) fn open_mailbox_hint(&self, key: &[u8], bytes: &[u8]) -> Option<Vec<u8>> {
        #[cfg(test)]
        HINT_OPEN_ATTEMPTS.with(|count| count.set(count.get() + 1));
        let sealed: Sealed = bounded(bytes)?;
        let signature: [u8; 64] = sealed.signature.try_into().ok()?;
        let mut message = b"MeshTalkMailboxHintV1\0".to_vec();
        message.extend_from_slice(key);
        message.extend_from_slice(&sealed.body);
        crate::identity::device::DeviceIdentity::verify(
            &self.identity.public().ed25519_pub,
            &message,
            &signature,
        )
        .then_some(sealed.body)
    }
    #[cfg(test)]
    pub(in crate::node::opaque_relay) fn clear_mailbox_targets_for_test(&self, key: &[u8]) {
        let sealed = self
            .opaque_receive_cache
            .lock()
            .unwrap()
            .get_checkpoint(key)
            .unwrap()
            .unwrap();
        let body = self.open_mailbox_hint(key, &sealed).unwrap();
        let mut receipt = receipt_body(&body).unwrap();
        receipt.completed.as_mut().unwrap().targets.clear();
        let sealed = self
            .seal_mailbox_hint(key, bincode::serialize(&receipt).unwrap())
            .unwrap();
        assert!(
            self.opaque_receive_cache
                .lock()
                .unwrap()
                .put_checkpoint(key, &sealed)
                .unwrap()
        );
    }

    pub(super) fn mailbox_local_binding(&self) -> Result<(i64, i64), LogError> {
        let log = self.log.lock().expect("log lock");
        let repo = log.repository()?;
        repo.mailbox_revisions()
    }
    #[cfg(test)]
    pub(super) fn load_mailbox_receipt(
        &self,
        key: &[u8],
        conv: ConversationId,
    ) -> Result<Receipt, LogError> {
        self.load_mailbox_receipt_with_runtime(key, conv, MailboxIntent::Duplex, None)
            .map(|loaded| loaded.receipt)
    }
    // Memoize only signature verification for bytes actually read from storage.
    // A digest collision in the slot index replaces an entry. A hit requires
    // equality of the entire digest, including the signer and exact mailbox key.
    fn open_receipt_hint(&self, key: &[u8], bytes: &[u8]) -> Option<Vec<u8>> {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(self.identity.public().ed25519_pub);
        hash.update((key.len() as u64).to_be_bytes());
        hash.update(key);
        hash.update(bytes);
        let digest: [u8; 32] = hash.finalize().into();
        let slot = usize::from(digest[0]);
        let hit = self
            .opaque_upload_cache
            .lock()
            .expect("upload cache")
            .verified_receipts
            .get(slot)
            == Some(&Some(digest));
        if hit {
            return bounded::<Sealed>(bytes).map(|sealed| sealed.body);
        }
        let body = self.open_mailbox_hint(key, bytes)?;
        let mut cache = self.opaque_upload_cache.lock().expect("upload cache");
        cache.verified_receipts.resize(256, None);
        cache.verified_receipts[slot] = Some(digest);
        Some(body)
    }

    pub(super) fn load_mailbox_receipt_with_runtime(
        &self,
        key: &[u8],
        conv: ConversationId,
        intent: MailboxIntent,
        hot: Option<Receipt>,
    ) -> Result<LoadedReceipt, LogError> {
        let mut prior_dispatch = None;
        // Release the receive/storage owner before consulting lightweight work
        // evidence in the upload cache; the two cache locks are never nested.
        let ((epoch, source), runtime, bytes) = if let Some(receipt) = hot {
            let (epoch, source) = self.mailbox_local_binding()?;
            let cache = self.opaque_receive_cache.lock().expect("opaque cache");
            let runtime = cache.session_epoch();
            if receipt.runtime == runtime
                && validate_receipt(&receipt, conv, epoch, source, runtime).is_ok()
            {
                drop(cache);
                self.observe_mailbox_work(reason::RECEIPT_HOT, None);
                return Ok(loaded_receipt(receipt));
            }
            ((epoch, source), runtime, cache.checkpoint_with_origin(key))
        } else {
            let cache = self.opaque_receive_cache.lock().expect("opaque cache");
            let (binding, bytes) = cache.mailbox_checkpoint(&self.log, key)?;
            (binding, cache.session_epoch(), bytes)
        };
        let warm = bytes.is_ok();
        let origin;
        if let Ok((Some(bytes), from_reserve)) = bytes {
            let body = self.open_receipt_hint(key, &bytes);
            if intent == MailboxIntent::HistoryPublication
                && key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX)
                && let Some(interrupted) = body
                    .as_deref()
                    .and_then(|b| b.strip_prefix(INTERRUPTED_MARKER))
                    .and_then(bounded::<InterruptedDispatch>)
                && interrupted.qualifies(conv, epoch, source)
            {
                // A fresh delta and the live order still have to qualify each
                // rank. Do not warm a blank receipt over this evidence.
                activity(Activity::PartialPublicationLoaded);
                self.observe_mailbox_work(reason::RECEIPT_DURABLE, None);
                let mut loaded = LoadedReceipt::empty(
                    epoch,
                    source,
                    runtime,
                    RetainedOrigin::NoCursor,
                    Some(Box::new(interrupted.ranks)),
                    false,
                );
                if from_reserve {
                    loaded.legacy_prefix = Some(bytes.into_boxed_slice());
                }
                return Ok(loaded);
            }
            let rejection = match checked_receipt(body, conv, epoch, source, runtime) {
                Ok(mut receipt) => {
                    // Heavy-owner eviction is not new work. Only a finished
                    // attempt recorded by this Node, for this exact signed repair
                    // and policy, may retain its spent bitmap. Restart, expiry,
                    // source changes or missing evidence keep normal recovery.
                    let settled = receipt.runtime == runtime
                        && receipt.repair.as_ref().is_some_and(|repair| {
                            self.opaque_upload_cache
                                .lock()
                                .expect("upload cache")
                                .settled_repairs
                                .contains(
                                    key,
                                    self.privacy.generation.load(Ordering::Acquire),
                                    (epoch, source),
                                    repair,
                                    std::time::Instant::now(),
                                )
                        });
                    if !settled {
                        if receipt.repair.as_ref().is_some_and(|repair| !repair.active) {
                            receipt.repair = None;
                        } else if let Some(repair) = receipt.repair.as_mut() {
                            repair.spent.fill(0);
                        }
                    }
                    // Validation above rejects old session-only authority before
                    // attaching reusable durable progress to this runtime.
                    receipt.runtime = runtime;
                    self.observe_mailbox_work(reason::RECEIPT_DURABLE, None);
                    return Ok(loaded_receipt(receipt));
                }
                Err((reason, prior)) => {
                    // Only the private manifest phase writes sparse file ranks.
                    // Never carry a dense prefix past a requested manifest.
                    if intent == MailboxIntent::HistoryPublication
                        || (intent == MailboxIntent::FileDispatch
                            && prior.as_ref().is_some_and(|ranks| {
                                ranks.dense.is_none() && ranks.sparse.is_some()
                            }))
                    {
                        prior_dispatch = prior;
                    }
                    reason
                }
            };
            origin = match rejection {
                PublicationRejection::Session => RetainedOrigin::SessionExpired,
                PublicationRejection::Source | PublicationRejection::Epoch => {
                    RetainedOrigin::LocalChange
                }
                _ => RetainedOrigin::Invalid,
            };
            if key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX) {
                rejection.observe();
            }
            self.observe_mailbox_work(reason::RECEIPT_REJECTED, None);
            // Reject the old completion immediately. A signed send-only
            // checkpoint can still supply ranks after fresh selection and
            // remote checks. Keep that bounded hint until it is replaced:
            // cancellation before the first delta must not erase it or
            // shadow it with an empty receipt in the hot owner.
            if prior_dispatch.is_none() {
                let _ = self
                    .opaque_receive_cache
                    .lock()
                    .expect("opaque cache")
                    .remove_checkpoint(key);
            }
        } else {
            if key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX) {
                activity(if bytes.is_err() {
                    Activity::PublicationReadError
                } else {
                    Activity::PublicationMissing
                });
            }
            origin = if bytes.is_err() {
                RetainedOrigin::ReadError
            } else {
                RetainedOrigin::Missing
            };
            self.observe_mailbox_work(reason::RECEIPT_MISSING, None);
        }
        Ok(LoadedReceipt::empty(
            epoch,
            source,
            runtime,
            origin,
            prior_dispatch,
            warm,
        ))
    }
}

impl LoadedReceipt {
    fn empty(
        epoch: i64,
        source: i64,
        runtime: [u8; 16],
        origin: RetainedOrigin,
        prior_dispatch: Option<Box<PriorDispatch>>,
        warm: bool,
    ) -> Self {
        Self {
            receipt: Receipt::from_cursor(None, epoch, source, runtime),
            warm: warm && prior_dispatch.is_none(),
            legacy_prefix: None,
            prior_dispatch,
            retained_origin: origin,
        }
    }
}

impl Node {
    pub(super) fn save_interrupted_dispatch(&self, p: &OpaqueMailboxProgress) {
        let active = state(p);
        if p.intent != MailboxIntent::HistoryPublication
            || active.history_done
            || active.receipt.completed.is_some()
            || !matches!(
                active.retained_origin,
                RetainedOrigin::Missing | RetainedOrigin::NoCursor
            )
        {
            return;
        }
        // Only record acknowledged ranks. The priority target, unsent tail and
        // this stream's local selection cursor must not survive a restart.
        let Some(pending) = active
            .lease
            .0
            .lock()
            .expect("upload entry")
            .pending_dispatch
            .clone()
        else {
            return;
        };
        let Ok((epoch, source)) = self.mailbox_local_binding() else {
            return;
        };
        if active.receipt.epoch != epoch || source < active.receipt.source_floor {
            return;
        }
        let hint = InterruptedDispatch {
            epoch,
            source,
            ranks: PriorDispatch {
                remote: pending.remote,
                upper: pending.floor.0,
                revision: pending.floor.1,
                dense: pending.dense,
                sparse: pending.sparse,
            },
        };
        if !hint.qualifies(p.mailbox.id(), epoch, source)
            || self.log.lock().expect("log lock").sync().is_err()
        {
            return;
        }
        let mut body = INTERRUPTED_MARKER.to_vec();
        if bincode::serialize_into(&mut body, &hint).is_ok()
            && let Some(bytes) = self.seal_mailbox_hint(&active.key, body)
        {
            let result = self
                .opaque_receive_cache
                .lock()
                .expect("opaque cache")
                .reserve_interrupted_publication(
                    &active.key,
                    &bytes,
                    active.legacy_prefix.as_deref(),
                );
            activity(match result {
                Ok(true) => Activity::PartialPublicationSaved,
                Ok(false) => Activity::PartialPublicationDeclined,
                Err(_) => Activity::PublicationWriteError,
            });
        }
    }

    pub(super) fn finish_mailbox_page(
        &self,
        p: &mut OpaqueMailboxProgress,
    ) -> Result<(), session::SessionError> {
        let page = state_mut(p).page.take().expect("active page");
        let active = state(p);
        let receipt = &active.receipt;
        // A retired mailbox retains its generation counters after the last
        // event is gone. A first empty probe has no progress to resume in
        // either case. Preserve the exact cursor in memory only.
        // Resets, failed loads and the first real delta still go to disk.
        let vacant = p.intent == MailboxIntent::Duplex
            && p.conversation.is_none()
            && page.complete
            && !page.reset
            && page.ids.is_empty()
            && page.cursor.first_seen.is_none()
            && page.cursor.after == 0
            && ((page.cursor.epoch == 0 && page.cursor.revision == 0)
                || (page.cursor.epoch > 0 && page.cursor.revision >= page.cursor.epoch))
            && page.cursor.window.is_none()
            && matches!(
                active.retained_origin,
                RetainedOrigin::Missing | RetainedOrigin::NoCursor
            )
            && active.repair_generation.is_none()
            && receipt.cursor.is_none()
            && receipt.has_only_cursor_fields();
        let active = state_mut(p);
        active.remote_done = page.complete;
        active.receipt.cursor = Some(page.cursor);
        if vacant {
            let (epoch, _) = self.mailbox_local_binding()?;
            if active.receipt.epoch != epoch {
                return Err(LogError::StaleCursor.into());
            }
            active.saved = Some(active.receipt.clone());
            active.lease.0.lock().expect("upload entry").receipt = active.saved.clone();
            return Ok(());
        }
        self.save_mailbox_receipt(p)
    }

    #[track_caller]
    pub(super) fn save_mailbox_receipt(
        &self,
        p: &mut OpaqueMailboxProgress,
    ) -> Result<(), session::SessionError> {
        self.validate_mailbox_repair(p)?;
        if state(p)
            .receipt
            .completed
            .as_ref()
            .is_some_and(|proof| proof.targets.len() > MAX_RESULTS)
        {
            return Err(session::SessionError::ResourceUnavailable);
        }
        // A send-only probe cannot promote unclassified restart work to
        // durable coverage. Keep the original signed hint until receive resumes.
        if matches!(
            state(p).receipt.session_rechecks,
            SessionRechecks::RestartPending(_)
        ) || state(p).saved.as_ref() == Some(&state(p).receipt)
        {
            return Ok(());
        }
        let (epoch, source) = self.mailbox_local_binding()?;
        if state(p).receipt.epoch != epoch {
            return Err(LogError::StaleCursor.into());
        }
        self.log.lock().expect("log lock").sync()?;
        state_mut(p).receipt.source_floor = source;
        state_mut(p).receipt.runtime = self
            .opaque_receive_cache
            .lock()
            .expect("opaque cache")
            .session_epoch();
        if state(p).page.is_some() {
            // A repair can save mid-page. Its cursor does not yet cover the
            // new IDs, so exact retry against that cursor would be unsound.
            state_mut(p).receipt.session_rechecks = SessionRechecks::None;
        }
        let body = receipt_bytes(&state(p).receipt)
            .map_err(|e| session::SessionError::Serialization(e.to_string()))?;
        if let Some(sealed) = self.seal_mailbox_hint(&state(p).key, body)
            && sealed.len() <= 16384
        {
            // Same bounded owner as upload views: optional durable cache failure
            // cannot throw away this runtime's already-classified finite work.
            {
                let mut entry = state(p).lease.0.lock().expect("upload entry");
                if let Some(generation) = state(p).repair_generation
                    && (self.privacy.generation.load(Ordering::Acquire) != generation
                        || entry.repair_generation != generation
                        || entry.repair_lease.is_none())
                {
                    return Err(LogError::StaleCursor.into());
                }
                entry.receipt = Some(state(p).receipt.clone());
            }
            let key = &state(p).key;
            let publication = key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX);
            let (primary, reserve) = {
                let cache = self.opaque_receive_cache.lock().expect("opaque cache");
                let completed = publication && state(p).receipt.completed.is_some();
                let primary = if completed {
                    cache.put_completed_publication_primary(key, &sealed)
                } else {
                    cache.put_checkpoint(key, &sealed)
                };
                let reserve = (completed && matches!(primary, Ok(false)))
                    .then(|| cache.reserve_completed_publication(key, &sealed));
                (primary, reserve)
            };
            if publication {
                activity(match &primary {
                    Ok(true) => Activity::PublicationAccepted,
                    Ok(false) => Activity::PublicationRefused,
                    Err(_) => Activity::PublicationWriteError,
                });
                match &reserve {
                    Some(Ok(true)) => activity(Activity::PublicationReserved),
                    Some(Err(_)) => activity(Activity::PublicationWriteError),
                    _ => {}
                }
            }
            let result = reserve.unwrap_or(primary);
            if let Err(error) = result {
                log::debug!("mailbox checkpoint unavailable: {error}");
            }
        }
        state_mut(p).saved = Some(state(p).receipt.clone());
        Ok(())
    }
    pub(super) fn cached_wrapper_id(
        &self,
        mailbox: ConversationId,
        inner: EventId,
    ) -> Option<EventId> {
        let key = hint_key(mailbox, inner);
        let bytes = self
            .opaque_receive_cache
            .lock()
            .expect("opaque cache")
            .get_wrapper_hint(&key)
            .ok()??;
        let body = self.open_mailbox_hint(&key, &bytes)?;
        let id: [u8; 32] = body.try_into().ok()?;
        Some(EventId::new(id))
    }
    pub(in crate::node::opaque_relay) fn remember_wrapper_id(
        &self,
        mailbox: ConversationId,
        inner: EventId,
        outer: EventId,
    ) -> bool {
        #[cfg(test)]
        WRAPPER_HINT_ATTEMPTS.with(|count| count.set(count.get() + 1));
        let key = hint_key(mailbox, inner);
        let Some(value) = self.seal_mailbox_hint(&key, outer.as_bytes().to_vec()) else {
            return false;
        };
        match self
            .opaque_receive_cache
            .lock()
            .expect("opaque cache")
            .put_wrapper_hint(&key, &value)
        {
            Ok(recorded) => recorded,
            Err(error) => {
                log::debug!("mailbox wrapper hint unavailable: {error}");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{account::Account, device::DeviceIdentity};
    use crate::postoffice::IndexedPostOffice;
    use crate::storage::profile::ProfileStorageLease;

    #[tokio::test]
    async fn semantic_pair_misses_share_one_read_and_corrupt_consent_does_not_hide_profile() {
        let dir = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let peer =
            crate::discovery::Announce::new_with_account(&remote, &Account::generate(), "peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        let mailbox = ConversationId::new([23; 32]);
        use crate::storage::database::observations::READ_GUARDS;
        let outer = EventId::new([44; 32]);
        let before = READ_GUARDS.get();
        assert!(!node.semantic_profile_seen(mailbox, outer).unwrap());
        assert!(
            !node
                .consent_transport_seen(mailbox, outer, &remote.public())
                .unwrap()
        );
        assert_eq!(READ_GUARDS.get() - before, 2);
        for id in [outer, EventId::new([45; 32])] {
            let before = READ_GUARDS.get();
            assert!(
                !node
                    .semantic_transport_seen(mailbox, id, &remote.public())
                    .unwrap()
            );
            assert_eq!(READ_GUARDS.get() - before, 1);
        }
        node.remember_semantic_profile(mailbox, outer, EventId::new([46; 32]), true)
            .unwrap();
        assert!(
            node.semantic_transport_seen(mailbox, outer, &remote.public())
                .unwrap()
        );
        let key = consent_hint_key(&node.account.public().ed25519_pub, mailbox, outer);
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .put_wrapper_hint(&key, b"broken")
            .unwrap();
        assert!(
            node.semantic_transport_seen(mailbox, outer, &remote.public())
                .unwrap()
        );
        // An unreadable consent sibling cannot hide a valid Profile.
        node.storage
            .database()
            .transaction(|c| {
                assert_eq!(
                    c.execute(
                        "UPDATE opaque_wrapper_ids SET value='invalid' WHERE key=?1",
                        [key.as_slice()]
                    )?,
                    1
                );
                Ok(())
            })
            .unwrap();
        assert!(
            node.semantic_transport_seen(mailbox, outer, &remote.public())
                .unwrap()
        );
        assert!(
            !node
                .semantic_transport_seen(ConversationId::new([47; 32]), outer, &remote.public())
                .unwrap()
        );
    }

    #[tokio::test]
    async fn semantic_pair_reopens_consent_after_unusable_profile() {
        let dir = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let peer =
            crate::discovery::Announce::new_with_account(&remote, &Account::generate(), "peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        let mailbox = ConversationId::new([11; 32]);
        let outer = EventId::new([12; 32]);
        let account = node.account.public().ed25519_pub;
        let epoch = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .receive_repair_revision()
            .unwrap();
        let consent = consent_hint_key(&account, mailbox, outer);
        let body = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(&([13u8; 32], [14u8; 32], true, epoch))
            .unwrap();
        let sealed = node.seal_mailbox_hint(&consent, body).unwrap();
        let profile = semantic_key(&account, mailbox, outer);
        {
            let cache = node.opaque_receive_cache.lock().unwrap();
            assert!(cache.put_wrapper_hint(&consent, &sealed).unwrap());
            assert!(cache.put_wrapper_hint(&profile, b"malformed").unwrap());
        }
        for _ in 0..2 {
            assert!(
                node.semantic_transport_seen(mailbox, outer, &remote.public())
                    .unwrap()
            );
        }
        // Even an authentic Profile is insufficient without the processing fact.
        node.remember_semantic_profile(mailbox, outer, EventId::new([15; 32]), false)
            .unwrap();
        assert!(!node.semantic_profile_seen(mailbox, outer).unwrap());
        assert!(
            node.semantic_transport_seen(mailbox, outer, &remote.public())
                .unwrap()
        );
        // Unlike malformed sealed bytes, TEXT fails the SQLite pair read.
        // The independent lookup must still recover the valid consent.
        node.storage
            .database()
            .transaction(|c| {
                assert_eq!(
                    c.execute(
                        "UPDATE opaque_wrapper_ids SET value='invalid' WHERE key=?1",
                        [profile.as_slice()]
                    )?,
                    1
                );
                Ok(())
            })
            .unwrap();
        assert!(
            node.semantic_transport_seen(mailbox, outer, &remote.public())
                .unwrap()
        );
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .put_wrapper_hint(&consent, b"broken")
            .unwrap();
        assert!(
            !node
                .semantic_transport_seen(mailbox, outer, &remote.public())
                .unwrap()
        );
    }

    #[tokio::test]
    async fn outbound_wrapper_lookup_reuses_only_authenticated_mailbox_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let peer = crate::discovery::Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        let mailbox = ConversationId::new([23; 32]);
        let other = ConversationId::new([24; 32]);
        let inner = EventId::new([25; 32]);
        let outer = EventId::new([26; 32]);
        node.remember_wrapper_id(mailbox, inner, outer);
        HINT_OPEN_ATTEMPTS.with(|n| n.set(0));
        for _ in 0..4 {
            assert_eq!(node.known_upload_wrapper(mailbox, inner), Some(outer));
        }
        assert_eq!(HINT_OPEN_ATTEMPTS.with(|n| n.get()), 1);
        assert_eq!(node.known_upload_wrapper(other, inner), None);
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .put_wrapper_hint(&hint_key(other, inner), b"bad")
            .unwrap();
        assert_eq!(node.known_upload_wrapper(other, inner), None);
        node.remember_wrapper_id(other, inner, inner);
        assert_eq!(node.known_upload_wrapper(other, inner), Some(inner));
        assert_eq!(node.known_upload_wrapper(mailbox, inner), Some(outer));

        let second = EventId::new([27; 32]);
        let second_outer = EventId::new([28; 32]);
        let missing = EventId::new([29; 32]);
        node.remember_wrapper_id(mailbox, second, second_outer);
        node.opaque_upload_cache.lock().unwrap().history_wrappers = HistoryWrappers::default();
        HINT_OPEN_ATTEMPTS.with(|n| n.set(0));
        let page = node.history_wrapper_page(mailbox, &[inner, second, missing]);
        assert_eq!(page[0], (inner, Some(outer)));
        assert_eq!(page[1], (second, Some(second_outer)));
        assert_eq!(page[2], (missing, None));
        assert_eq!(HINT_OPEN_ATTEMPTS.with(|n| n.get()), 2);
        assert_eq!(node.known_upload_wrapper(mailbox, inner), Some(outer));
        assert_eq!(
            node.known_upload_wrapper(mailbox, second),
            Some(second_outer)
        );
        assert_eq!(HINT_OPEN_ATTEMPTS.with(|n| n.get()), 2);
        use crate::storage::database::observations::READ_GUARDS;
        let before = READ_GUARDS.get();
        assert_eq!(
            node.priority_upload_wrapper(mailbox, second, &page),
            Some(second_outer)
        );
        assert_eq!(node.priority_upload_wrapper(mailbox, missing, &page), None);
        assert_eq!(READ_GUARDS.get(), before);
        let outside = EventId::new([30; 32]);
        assert_eq!(node.priority_upload_wrapper(mailbox, outside, &page), None);
        assert_eq!(READ_GUARDS.get() - before, 1);
        node.remember_wrapper_id(mailbox, missing, outer);
        // A miss is stable for this page only. New pages see a later mapping.
        assert_eq!(node.priority_upload_wrapper(mailbox, missing, &page), None);
        assert_eq!(page[2], (missing, None));
        assert_eq!(
            node.history_wrapper_page(mailbox, &[missing])[0],
            (missing, Some(outer))
        );
        // A second interleaved scan must not flush the first scope.
        for seq in 0..4096u64 {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&seq.to_be_bytes());
            node.remember_upload_wrapper(other, EventId::new(bytes), outer);
        }
        HINT_OPEN_ATTEMPTS.with(|n| n.set(0));
        assert_eq!(
            node.history_wrapper_page(mailbox, &[inner])[0],
            (inner, Some(outer))
        );
        assert_eq!(HINT_OPEN_ATTEMPTS.with(|n| n.get()), 0);
    }

    #[tokio::test]
    async fn repeated_single_upload_repairs_only_unrecorded_wrapper_hints() {
        let dir = tempfile::tempdir().unwrap();
        let peer = crate::discovery::Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        let mailbox = ConversationId::new([23; 32]);
        let other = ConversationId::new([24; 32]);
        let inner = EventId::new([25; 32]);
        let outer = EventId::new([26; 32]);
        let changed = EventId::new([27; 32]);
        let attempts = || WRAPPER_HINT_ATTEMPTS.with(|count| count.get());
        let forget = || {
            node.opaque_upload_cache.lock().unwrap().history_wrappers = HistoryWrappers::default()
        };
        WRAPPER_HINT_ATTEMPTS.with(|count| count.set(0));
        // Memory alone does not prove a previous write. A failed barrier
        // must leave the exact same mapping eligible for a later retry.
        node.remember_upload_wrapper(mailbox, inner, outer);
        let barrier = dir.path().join("events.log.opaque-receive");
        let offline = dir.path().join("offline");
        std::fs::rename(&barrier, &offline).unwrap();
        node.remember_single_upload(mailbox, inner, outer);
        std::fs::rename(offline, barrier).unwrap();
        assert_eq!(attempts(), 1);
        assert_eq!(node.cached_wrapper_id(mailbox, inner), None);
        node.remember_single_upload(mailbox, inner, outer);
        assert_eq!(node.cached_wrapper_id(mailbox, inner), Some(outer));
        for _ in 0..32 {
            node.remember_upload_wrapper(mailbox, inner, outer);
            node.remember_single_upload(mailbox, inner, outer);
        }
        assert_eq!(attempts(), 2);
        forget();
        assert_eq!(node.known_upload_wrapper(mailbox, inner), Some(outer));
        node.remember_single_upload(mailbox, inner, outer);
        forget();
        assert_eq!(
            node.history_wrapper_page(mailbox, &[inner])[0].1,
            Some(outer)
        );
        node.remember_single_upload(mailbox, inner, outer);
        assert_eq!(attempts(), 2);
        node.remember_single_upload(other, inner, outer);
        node.remember_single_upload(mailbox, inner, changed);
        assert_eq!(attempts(), 4);
        assert_eq!(node.cached_wrapper_id(mailbox, inner), Some(changed));
        assert_eq!(node.cached_wrapper_id(other, inner), Some(outer));
    }

    #[tokio::test]
    async fn outbound_wrapper_lookup_keeps_hot_page_members_at_capacity() {
        use crate::storage::database::observations::READ_GUARDS;
        let dir = tempfile::tempdir().unwrap();
        let peer = crate::discovery::Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        let mailbox = ConversationId::new([23; 32]);
        let other = ConversationId::new([24; 32]);
        let ids: [EventId; WRAPPER_PAGE_IDS] =
            std::array::from_fn(|i| EventId::new([i as u8 + 1; 32]));
        let outer = EventId::new([40; 32]);
        let cold = *ids.last().unwrap();
        let sealed = EventId::new([41; 32]);
        assert!(node.remember_wrapper_id(mailbox, cold, sealed));
        {
            let mut cache = node.opaque_upload_cache.lock().unwrap();
            let hints = &mut cache.history_wrappers;
            // The first replacement candidates are all hot on this page.
            for &id in &ids[..WRAPPER_PAGE_IDS - 1] {
                let pair = hints.remember(mailbox, id, outer);
                pair.shape = WrapperShape::Single;
                pair.hint_recorded = true;
            }
            hints.remember(other, ids[0], outer);
            for seq in WRAPPER_PAGE_IDS..HistoryWrappers::CAPACITY {
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&(seq as u64).to_le_bytes());
                hints.remember(other, EventId::new(bytes), outer);
            }
            assert_eq!(hints.pairs.len(), HistoryWrappers::CAPACITY);
        }
        let page = node.history_wrapper_page(mailbox, &ids);
        for (i, &id) in ids.iter().enumerate() {
            assert_eq!(page[i], (id, Some(if id == cold { sealed } else { outer })));
        }
        let before = READ_GUARDS.get();
        assert_eq!(node.history_wrapper_page(mailbox, &ids), page);
        assert_eq!(
            node.history_wrapper_page(mailbox, &[ids[0], cold, ids[0]]),
            [page[0], page[WRAPPER_PAGE_IDS - 1], page[0]]
        );
        assert_eq!(READ_GUARDS.get(), before);
        let cache = node.opaque_upload_cache.lock().unwrap();
        let hints = &cache.history_wrappers;
        assert_eq!(hints.pairs.len(), HistoryWrappers::CAPACITY);
        assert!(!hints.pairs.contains_key(&(other, ids[0])));
        for &id in &ids[..WRAPPER_PAGE_IDS - 1] {
            let pair = &hints.pairs[&(mailbox, id)];
            assert_eq!(pair.shape, WrapperShape::Single);
            assert!(pair.hint_recorded);
        }
    }

    #[tokio::test]
    async fn outbound_wrapper_lookup_batches_only_known_single_shapes() {
        let dir = tempfile::tempdir().unwrap();
        let peer = crate::discovery::Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        let mailbox = ConversationId::new([23; 32]);
        let mut ids = Vec::new();
        for seq in 1..=WRAPPER_PAGE_IDS {
            let event = Event::new(
                &node.identity,
                mailbox,
                seq as u64,
                vec![],
                seq as u64,
                0,
                EventKind::Message,
                vec![7; if seq == 1 { MAX_INNER_BYTES } else { 64 }],
            );
            ids.push(event.id);
            node.remember_upload_wrapper(mailbox, event.id, EventId::new([seq as u8; 32]));
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        let reads = || {
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts()
        };
        let before = reads();
        SHAPE_PAGES.with(|count| count.set(0));
        let page = node.history_wrapper_page(mailbox, &ids);
        assert_eq!(page.len(), WRAPPER_PAGE_IDS);
        let shape = |id| {
            node.opaque_upload_cache
                .lock()
                .unwrap()
                .history_wrappers
                .pairs[&(mailbox, id)]
                .shape
        };
        assert_eq!(shape(ids[0]), WrapperShape::Unknown);
        for id in &ids[1..] {
            assert_eq!(shape(*id), WrapperShape::Single);
        }
        assert_eq!(node.history_wrapper_page(mailbox, &ids), page);
        assert_eq!(SHAPE_PAGES.with(|count| count.get()), 1);
        let missing = EventId::new([90; 32]);
        node.remember_upload_wrapper(mailbox, missing, missing);
        node.history_wrapper_page(mailbox, &[ids[0], missing]);
        assert_eq!(shape(missing), WrapperShape::Unknown);
        assert_eq!(reads(), before);
        assert!(matches!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .headers_by_id(&[missing; 17]),
            Err(LogError::InvalidPageBudget)
        ));
    }

    #[test]
    fn previous_receipt_preserves_receive_progress_without_upload_completion() {
        let cursor = MailboxCursor {
            store_uuid: [3; 16],
            conversation: ConversationId::new([5; 32]),
            epoch: 4,
            first_seen: Some(10),
            revision: 8,
            after: 17,
            window: Some((20, 9)),
        };
        let pending = vec![EventId::new([8; 32])];
        let old = PreviousReceipt {
            cursor: Some(cursor.clone()),
            pending: pending.clone(),
            epoch: 2,
            source_floor: 7,
            runtime: [1; 16],
            session_only: true,
        };
        let decoded = receipt_body(&bincode::serialize(&old).unwrap()).unwrap();
        assert_eq!(decoded.cursor, Some(cursor));
        assert_eq!(decoded.pending, pending);
        assert_eq!(decoded.epoch, 2);
        assert_eq!(decoded.source_floor, 7);
        assert_eq!(decoded.runtime, [1; 16]);
        assert!(decoded.session_only);
        assert!(decoded.completed.is_none());
        let upgraded = receipt_body(&bincode::serialize(&decoded).unwrap()).unwrap();
        assert!(upgraded == decoded);
    }

    #[test]
    fn mailbox_session_rechecks_are_bounded_ordered_and_fail_closed() {
        let conv = ConversationId::new([5; 32]);
        let mut receipt = Receipt {
            cursor: Some(MailboxCursor {
                store_uuid: [3; 16],
                conversation: conv,
                epoch: 4,
                first_seen: Some(10),
                revision: 8,
                after: 80,
                window: None,
            }),
            pending: Vec::new(),
            epoch: 2,
            source_floor: 7,
            runtime: [1; 16],
            session_only: false,
            session_rechecks: SessionRechecks::None,
            completed: None,
            sparse: None,
            dispatched: None,
            repair: None,
        };
        let ids: Vec<_> = (0..MAX_SESSION_RECHECKS)
            .map(|n| EventId::new([n as u8; 32]))
            .collect();
        for id in &ids {
            receipt.note_session_only(*id);
        }
        receipt.note_session_only(ids[0]);
        let bytes = receipt_bytes(&receipt).unwrap();
        assert!(bytes.starts_with(SESSION_RECHECK_MARKER));
        assert!(bounded::<Receipt>(&bytes).is_none());
        let read = |runtime| {
            checked_receipt(Some(bytes.clone()), conv, 2, 7, runtime)
                .ok()
                .unwrap()
        };
        assert!(read([1; 16]) == receipt);
        let mut cold = read([2; 16]);
        assert!(!cold.session_only);
        assert_eq!(cold.cursor, receipt.cursor);
        assert!(cold.pending.is_empty());
        assert!(checked_receipt(Some(bytes.clone()), conv, 3, 7, [2; 16]).is_err());
        assert!(checked_receipt(Some(bytes.clone()), conv, 2, 6, [2; 16]).is_err());
        assert!(
            checked_receipt(
                Some(bytes.clone()),
                ConversationId::new([6; 32]),
                2,
                7,
                [2; 16]
            )
            .is_err()
        );

        let mut incoming = VecDeque::new();
        let fresh: Vec<_> = (128..192).map(|n| EventId::new([n; 32])).collect();
        cold.queue_receive_page(&mut incoming, &fresh);
        assert!(incoming.iter().eq(ids.iter().chain(&fresh)));
        assert!(cold.pending.is_empty());
        // An interrupted repair must not persist coverage of any unexamined ID.
        assert!(
            receipt_body(&receipt_bytes(&cold).unwrap())
                .unwrap()
                .cursor
                .is_none()
        );
        let mut reset = read([2; 16]);
        reset.reset_receive_cursor();
        incoming.clear();
        reset.queue_receive_page(&mut incoming, &fresh);
        assert!(incoming.iter().eq(&fresh));

        let overflow = EventId::new([255; 32]);
        let mut too_many = ids.clone();
        too_many.push(overflow);
        for invalid in [vec![], vec![ids[0]; 2], too_many] {
            let mut malformed = SESSION_RECHECK_MARKER.to_vec();
            bincode::serialize_into(&mut malformed, &(&receipt, invalid)).unwrap();
            assert!(receipt_body(&malformed).is_none());
        }
        let rejected = |encoded| checked_receipt(Some(encoded), conv, 2, 7, [2; 16]).is_err();
        assert!(rejected(bincode::serialize(&receipt).unwrap()));
        receipt.pending.push(overflow);
        assert!(rejected(receipt_bytes(&receipt).unwrap()));
        receipt.pending.clear();
        receipt.note_session_only(overflow);
        receipt.note_session_only(ids[0]);
        assert!(rejected(receipt_bytes(&receipt).unwrap()));
        receipt.reset_receive_cursor();
        assert!(!receipt.session_only);
        assert!(matches!(receipt.session_rechecks, SessionRechecks::None));
    }

    #[test]
    fn interrupted_dispatch_cannot_certify_a_receipt_or_bridge_unacknowledged_ranks() {
        let proof = fixture_certificate();
        let mailbox = proof.remote.conversation;
        let mut hint = InterruptedDispatch {
            epoch: 2,
            source: 7,
            ranks: PriorDispatch {
                remote: proof.remote,
                upper: proof.upper,
                revision: proof.revision,
                dense: Some(DispatchedRanks {
                    job: [3; 16],
                    last: 5,
                }),
                sparse: Some(SparseDispatch {
                    job: [3; 16],
                    runs: vec![(7, 9), (12, 14)],
                }),
            },
        };
        let mut bytes = INTERRUPTED_MARKER.to_vec();
        bincode::serialize_into(&mut bytes, &hint).unwrap();
        assert!(receipt_body(&bytes).is_none());
        let loaded = bounded::<InterruptedDispatch>(&bytes[INTERRUPTED_MARKER.len()..]).unwrap();
        assert!(loaded.qualifies(mailbox, 2, 7));
        assert!(!loaded.ranks.sparse.unwrap().contains(10));
        assert!(!hint.qualifies(mailbox, 1, 7));
        assert!(!hint.qualifies(mailbox, 2, 6));
        assert!(!hint.qualifies(ConversationId::new([99; 32]), 2, 7));
        let first_seen = hint.ranks.remote.first_seen.take();
        assert!(!hint.qualifies(mailbox, 2, 7));
        hint.ranks.remote.first_seen = first_seen;
        hint.ranks.sparse.as_mut().unwrap().job = [4; 16];
        assert!(!hint.qualifies(mailbox, 2, 7));
        hint.ranks.sparse.as_mut().unwrap().job = [3; 16];
        hint.ranks.sparse.as_mut().unwrap().runs.push((12, 17));
        assert!(!hint.qualifies(mailbox, 2, 7));
        hint.ranks.sparse.as_mut().unwrap().runs = (0..SparseDispatch::LIMIT as i64)
            .map(|n| (10 + n * 2, 10 + n * 2))
            .collect();
        assert!(hint.qualifies(mailbox, 2, 7));
        let mut body = INTERRUPTED_MARKER.to_vec();
        bincode::serialize_into(&mut body, &hint).unwrap();
        let max = Sealed {
            body,
            signature: vec![0; 64],
        };
        assert!(bincode::serialized_size(&max).unwrap() <= 2048);
        hint.ranks.sparse = None;
        hint.ranks.dense = None;
        assert!(!hint.qualifies(mailbox, 2, 7));
    }

    #[test]
    fn publication_rejection_distinguishes_stale_proof_from_unreadable_bytes() {
        use PublicationRejection::*;
        let proof = fixture_certificate();
        let conv = proof.remote.conversation;
        let mut receipt = Receipt {
            cursor: None,
            pending: Vec::new(),
            epoch: 2,
            source_floor: 7,
            runtime: [1; 16],
            session_only: false,
            session_rechecks: SessionRechecks::None,
            completed: Some(proof),
            sparse: None,
            dispatched: Some(DispatchedRanks {
                job: [3; 16],
                last: 4,
            }),
            repair: None,
        };
        let check = |body| {
            checked_receipt(body, conv, 2, 7, [2; 16])
                .err()
                .map(|(reason, _)| reason)
        };
        let classify = |r: &Receipt| check(Some(receipt_bytes(r).unwrap()));
        assert_eq!(check(None), Some(Envelope));
        assert_eq!(check(Some(vec![255])), Some(Body));
        assert_eq!(classify(&receipt), None);
        receipt.session_only = true;
        assert_eq!(classify(&receipt), Some(Session));
        receipt.source_floor = 8;
        assert_eq!(classify(&receipt), Some(Source));
        receipt.epoch = 1;
        assert_eq!(classify(&receipt), Some(Epoch));
        let prior = |r: &Receipt| {
            checked_receipt(Some(receipt_bytes(r).unwrap()), conv, 2, 7, [2; 16])
                .err()
                .and_then(|(_, prior)| prior)
        };
        assert!(prior(&receipt).is_none());
        receipt.session_only = false;
        assert!(prior(&receipt).is_none(), "source rollback");
        receipt.source_floor = 7;
        assert!(prior(&receipt).is_some_and(|p| p.dense == receipt.dispatched));
        receipt.epoch = 3;
        assert!(prior(&receipt).is_none(), "epoch rollback");
        receipt.epoch = 1;
        receipt.session_only = true;
        assert!(prior(&receipt).is_none(), "session-only proof");
        receipt.session_only = false;
        let mut wrong_scope = receipt.clone();
        wrong_scope.completed.as_mut().unwrap().remote.conversation = ConversationId::new([9; 32]);
        assert!(prior(&wrong_scope).is_none(), "wrong mailbox");
        receipt.epoch = 2;
        receipt.source_floor = -1;
        assert_eq!(classify(&receipt), Some(Source));
        receipt.source_floor = 6;
        receipt.session_only = false;
        receipt.completed.as_mut().unwrap().remote.conversation = ConversationId::new([9; 32]);
        assert_eq!(classify(&receipt), Some(Shape));
    }

    #[test]
    fn sparse_dispatch_preserves_gaps_and_rejects_invalid_signed_shapes() {
        let mut sparse = SparseDispatch {
            job: [7; 16],
            runs: Vec::new(),
        };
        for n in 0..=SparseDispatch::LIMIT {
            sparse.acknowledge((n * 2) as i64);
        }
        assert_eq!(sparse.runs.len(), SparseDispatch::LIMIT);
        assert!(!sparse.contains(1));
        assert!(!sparse.contains((SparseDispatch::LIMIT * 2) as i64));
        sparse.acknowledge(1);
        assert_eq!(sparse.runs[0], (0, 2));
        assert!(!sparse.contains(3));
        let mut receipt = Receipt {
            cursor: None,
            pending: vec![],
            epoch: 1,
            source_floor: 1,
            runtime: [1; 16],
            session_only: false,
            session_rechecks: SessionRechecks::None,
            completed: Some(fixture_certificate()),
            repair: None,
            dispatched: None,
            sparse: Some(sparse),
        };
        let bytes = receipt_bytes(&receipt).unwrap();
        assert!(receipt_body(&bytes).unwrap() == receipt);
        assert!(receipt_body(&bytes[..bytes.len() - 1]).is_none());
        receipt.sparse.as_mut().unwrap().runs[1] = (2, 5);
        assert!(receipt_body(&receipt_bytes(&receipt).unwrap()).is_none());
    }

    fn fixture_certificate() -> CompletedUpload {
        CompletedUpload {
            local: bincode::deserialize(&[7_u8; 32]).unwrap(),
            directory_revision: None,
            remote: RemoteBinding {
                store_uuid: [3; 16],
                conversation: ConversationId::new([5; 32]),
                epoch: 4,
                first_seen: Some(10),
            },
            upper: 20,
            revision: 9,
            targets: Vec::new(),
        }
    }

    #[test]
    fn previous_completed_receipt_keeps_receive_progress_and_drops_old_proof() {
        for complete in [false, true] {
            let proof = fixture_certificate();
            let old = PreviousCompletedReceipt {
                cursor: Some(MailboxCursor {
                    store_uuid: [3; 16],
                    conversation: ConversationId::new([5; 32]),
                    epoch: 4,
                    first_seen: Some(10),
                    revision: 8,
                    after: 17,
                    window: Some((20, 9)),
                }),
                pending: vec![EventId::new([8; 32])],
                epoch: 2,
                source_floor: 7,
                runtime: [1; 16],
                session_only: true,
                completed: complete.then_some(PreviousCompletedUpload {
                    local: proof.local,
                    remote: proof.remote,
                    upper: proof.upper,
                    revision: proof.revision,
                }),
            };
            let decoded = receipt_body(&bincode::serialize(&old).unwrap()).unwrap();
            assert_eq!(decoded.cursor, old.cursor);
            assert_eq!(decoded.pending, old.pending);
            assert_eq!(decoded.epoch, old.epoch);
            assert_eq!(decoded.source_floor, old.source_floor);
            assert_eq!(decoded.runtime, old.runtime);
            assert_eq!(decoded.session_only, old.session_only);
            assert!(decoded.completed.is_none());
        }
    }

    #[test]
    fn previous_target_receipt_preserves_receive_cursor_and_qualified_upload_proof() {
        let mut proof = fixture_certificate();
        proof
            .targets
            .push((EventId::new([8; 32]), EventId::new([9; 32])));
        let old = PreviousTargetReceipt {
            cursor: Some(MailboxCursor {
                store_uuid: [3; 16],
                conversation: ConversationId::new([5; 32]),
                epoch: 4,
                first_seen: Some(10),
                revision: 8,
                after: 17,
                window: Some((20, 9)),
            }),
            pending: vec![EventId::new([8; 32])],
            epoch: 2,
            source_floor: 7,
            runtime: [1; 16],
            session_only: false,
            completed: Some(proof),
        };
        let decoded = receipt_body(&bincode::serialize(&old).unwrap()).unwrap();
        assert_eq!(decoded.cursor, old.cursor);
        assert_eq!(decoded.pending, old.pending);
        assert!(decoded.completed == old.completed);
        assert!(decoded.repair.is_none());
    }

    #[test]
    fn qualified_targets_fifo_is_bounded_and_receipt_fits_existing_envelope() {
        let id = |number: u64| {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&number.to_be_bytes());
            EventId::new(bytes)
        };
        let mut proof = fixture_certificate();
        for number in 0..65 {
            proof.remember_target(id(number), id(number + 100));
        }
        assert_eq!(proof.targets.len(), MAX_RESULTS);
        assert_eq!(proof.targets.first(), Some(&(id(1), id(101))));
        let unchanged = proof.targets.clone();
        proof.remember_target(id(1), id(101));
        assert_eq!(
            proof.targets, unchanged,
            "hits cannot refresh FIFO position"
        );
        proof.remember_target(id(65), id(165));
        assert_eq!(proof.targets.first(), Some(&(id(2), id(102))));
        let mut receipt = Receipt {
            cursor: None,
            pending: (0..MAX_PENDING as u64).map(id).collect(),
            epoch: 0,
            source_floor: 0,
            runtime: [0; 16],
            session_only: false,
            session_rechecks: SessionRechecks::None,
            completed: Some(proof),
            sparse: None,
            dispatched: None,
            repair: Some(Repair {
                captured: MailboxCursor {
                    store_uuid: [3; 16],
                    conversation: ConversationId::new([5; 32]),
                    epoch: 4,
                    first_seen: Some(10),
                    revision: 8,
                    after: 17,
                    window: Some((20, 9)),
                },
                witness: [7; 32],
                active: true,
                scan: MailboxCursor {
                    store_uuid: [3; 16],
                    conversation: ConversationId::new([5; 32]),
                    epoch: 4,
                    first_seen: Some(10),
                    revision: 8,
                    after: 0,
                    window: Some((20, 9)),
                },
                page: Some(RepairPage {
                    cursor: MailboxCursor {
                        store_uuid: [3; 16],
                        conversation: ConversationId::new([5; 32]),
                        epoch: 4,
                        first_seen: Some(10),
                        revision: 8,
                        after: 17,
                        window: Some((20, 9)),
                    },
                    ids: (0..64).map(id).collect(),
                    next: 3,
                    complete: false,
                }),
                rewind: true,
                focus: Some((id(90), id(91))),
                conversation: ConversationId::new([6; 32]),
                local_epoch: 2,
                global_epoch: Some(4),
                owner: id(90),
                spent: [255; 32],
                scan_complete: false,
            }),
        };
        let original = bincode::serialize(&receipt).unwrap();
        assert_eq!(receipt_bytes(&receipt).unwrap(), original);
        assert!(receipt_body(&original).unwrap().dispatched.is_none());
        receipt.completed.as_mut().unwrap().directory_revision = Some(17);
        let warm = receipt_bytes(&receipt).unwrap();
        assert_eq!(warm, original);
        assert!(
            receipt_body(&warm)
                .unwrap()
                .completed
                .unwrap()
                .directory_revision
                .is_none()
        );
        receipt.completed.as_mut().unwrap().directory_revision = None;
        receipt.dispatched = Some(DispatchedRanks {
            job: [4; 16],
            last: 1024,
        });
        let body = receipt_bytes(&receipt).unwrap();
        assert!(receipt_body(&body).unwrap() == receipt);
        assert!(receipt_body(&body[..body.len() - 1]).is_none());
        assert!(
            bincode::serialized_size(&Sealed {
                body: body.clone(),
                signature: vec![0; 64]
            })
            .unwrap()
                <= 16384
        );
        assert!(receipt_body(&body).is_some());
        receipt
            .completed
            .as_mut()
            .unwrap()
            .targets
            .push((id(66), id(166)));
        assert!(
            receipt_body(&bincode::serialize(&receipt).unwrap()).is_none(),
            "oversized new proof must not decode as a legacy receipt"
        );
    }

    #[tokio::test]
    async fn repair_entry_lease_survives_round_drop_and_releases_on_policy_idle_and_eviction() {
        let root = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let proof = crate::discovery::Announce::new_with_account(
            &remote,
            &Account::generate(),
            "Remote",
            47475,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.set_post_office_permissions(false, true);
        let install = |key: &[u8]| {
            let (lease, retired) = {
                node.opaque_upload_cache
                    .lock()
                    .unwrap()
                    .acquire(
                        key,
                        UploadScope::ReceiveOnly,
                        node.privacy.generation.load(Ordering::Acquire),
                        std::time::Instant::now(),
                    )
                    .unwrap()
            };
            drop(retired);
            let guard = node.acquire_profile_compaction_lease().unwrap();
            {
                let mut entry = lease.0.lock().unwrap();
                entry.repair_generation = node.privacy.generation.load(Ordering::Acquire);
                entry.repair_progress = std::time::Instant::now();
                entry.repair_lease = Some(guard);
            }
            lease
        };
        let count = || node.profile_compaction_leases.lock().unwrap().active;
        drop(install(b"repair"));
        assert_eq!(
            count(),
            1,
            "watchdog dropping an operation must preserve the active job lease"
        );
        node.set_post_office_permissions(false, false);
        assert_eq!(count(), 0);
        node.set_post_office_permissions(false, true);
        drop(install(b"repair"));
        node.set_post_office_enabled(false);
        assert_eq!(count(), 0);
        node.set_post_office_enabled(true);
        drop(install(b"repair"));
        node.privacy.generation.fetch_add(1, Ordering::AcqRel);
        node.drain_profile_compaction().unwrap();
        assert_eq!(
            count(),
            0,
            "broader authorization replacement must release abandoned protection"
        );
        let lease = install(b"repair");
        lease.0.lock().unwrap().repair_progress =
            std::time::Instant::now() - std::time::Duration::from_secs(31);
        node.drain_profile_compaction().unwrap();
        assert_eq!(
            count(),
            0,
            "even a busy stalled job must stop pinning compaction after its progress deadline"
        );
        drop(lease);
        let lease = install(b"repair");
        lease.0.lock().unwrap().used =
            std::time::Instant::now() - std::time::Duration::from_secs(31);
        node.drain_profile_compaction().unwrap();
        assert_eq!(
            count(),
            1,
            "old LRU/request time cannot expire recent meaningful repair progress"
        );
        drop(lease);
        node.set_post_office_permissions(false, false);
        node.set_post_office_permissions(false, true);
        let lease = install(b"repair");
        lease.0.lock().unwrap().used =
            std::time::Instant::now() - std::time::Duration::from_secs(1);
        drop(lease);
        for number in 0..MAX_VIEWS {
            let acquired = {
                node.opaque_upload_cache
                    .lock()
                    .unwrap()
                    .acquire(
                        &[number as u8],
                        UploadScope::ReceiveOnly,
                        node.privacy.generation.load(Ordering::Acquire),
                        std::time::Instant::now(),
                    )
                    .unwrap()
            };
            drop(acquired);
        }
        assert_eq!(
            count(),
            0,
            "bounded entry eviction must release the evicted job lease"
        );
    }

    #[test]
    fn repair_runtime_id_budget_rejects_overflow_and_recovers_after_reclamation() {
        let mut cache = UploadCache::default();
        let (lease, retired) = cache
            .acquire(
                b"repair",
                UploadScope::ReceiveOnly,
                0,
                std::time::Instant::now(),
            )
            .unwrap();
        drop(retired);
        let mut entry = lease.0.lock().unwrap();
        let id = |n: usize| {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&(n as u64).to_le_bytes());
            EventId::new(bytes)
        };
        for number in 0..MAX_REPAIR_HINT_BYTES / 64 {
            entry.remember_repair_hint(id(number), id(number)).unwrap();
        }
        let next = id(MAX_REPAIR_HINT_BYTES);
        assert!(matches!(
            entry.remember_repair_hint(next, next),
            Err(session::SessionError::ResourceUnavailable)
        ));
        assert!(matches!(
            entry.remember_repair_declaration(next),
            Err(session::SessionError::ResourceUnavailable)
        ));
        entry.remember_repair_hint(id(0), next).unwrap();
        entry.repair_hints.remove(&id(1));
        assert!(entry.remember_repair_declaration(next).unwrap());
        assert!(!entry.remember_repair_declaration(next).unwrap());
    }

    async fn connection(
        node: &Node,
        office: IndexedPostOffice,
        relay: &DeviceIdentity,
    ) -> (
        crate::transport::SecureChannel<tokio::io::DuplexStream>,
        tokio::task::JoinHandle<usize>,
    ) {
        let keys = relay.secret_bytes();
        let (client, server) = tokio::io::duplex(256 * 1024);
        let task = tokio::spawn(async move {
            let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
            let mut channel = crate::transport::SecureChannel::accept(server, &identity)
                .await
                .unwrap();
            let store = Mutex::new(office);
            let budget = session::RemoteHaveBudget::default();
            let mut authorized = None;
            let mut custody = 0;
            while let Ok(bytes) = channel.recv().await {
                custody += usize::from(session::durable_have_query_for_test(&bytes).is_some());
                crate::postoffice::mailbox_service::serve(
                    &mut channel,
                    &store,
                    &bytes,
                    &budget,
                    &mut authorized,
                )
                .await
                .unwrap();
            }
            custody
        });
        let channel =
            crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public()))
                .await
                .unwrap();
        (channel, task)
    }

    #[tokio::test]
    async fn cancelled_publication_resumes_after_last_accepted_row_within_page() {
        interrupted_upload(Interruption::History).await;
    }

    #[tokio::test]
    async fn cancelled_file_dispatch_resumes_only_on_the_same_relay_store() {
        interrupted_upload(Interruption::File).await;
        interrupted_upload(Interruption::ReplacedFileStore).await;
    }

    #[tokio::test]
    async fn cancelled_history_publication_resumes_after_competing_views_evict_its_cursor() {
        interrupted_upload(Interruption::DisplacedHistory).await;
        interrupted_upload(Interruption::DisplacedHistoryWithNewSource).await;
    }

    #[tokio::test]
    async fn displaced_file_dispatch_preserves_only_a_current_relay_and_source_prefix() {
        interrupted_upload(Interruption::DisplacedFile).await;
        interrupted_upload(Interruption::DisplacedFileWithReplacement).await;
        interrupted_upload(Interruption::DisplacedFileWithNewSource).await;
    }

    enum Interruption {
        DisplacedFile,
        DisplacedFileWithReplacement,
        DisplacedFileWithNewSource,
        History,
        File,
        ReplacedFileStore,
        DisplacedHistory,
        DisplacedHistoryWithNewSource,
    }

    fn publication_fixture(
        root: &std::path::Path,
        relay_root: &std::path::Path,
    ) -> (
        Arc<Node>,
        crate::identity::device::PublicIdentity,
        DeviceIdentity,
        IndexedPostOffice,
        ConversationId,
        Vec<EventId>,
    ) {
        use crate::eventlog::{Event, EventKind};
        let remote = DeviceIdentity::generate();
        let peer = remote.public();
        let proof = crate::discovery::Announce::new_with_account(
            &remote,
            &Account::generate(),
            "Peer",
            47475,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            root,
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.set_bridge_discovery_enabled(true);
        let conversation =
            crate::node::conversation::dm_conversation_id(&node.identity.public(), &peer);
        let relay = DeviceIdentity::generate();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(relay_root).unwrap(),
            &relay_root.join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let mut expected = Vec::new();
        for seq in 1..=9 {
            let event = Event::new(
                &node.identity,
                conversation,
                seq,
                expected.last().copied().into_iter().collect(),
                seq,
                0,
                EventKind::Message,
                vec![7; 32],
            );
            expected.push(event.id);
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        (node, peer, relay, office, conversation, expected)
    }

    #[tokio::test]
    async fn stale_file_completion_does_not_rewind_replacement_progress() {
        use crate::eventlog::sync::network::NetworkSyncStore;
        let root = tempfile::tempdir().unwrap();
        let original = tempfile::tempdir().unwrap();
        let replacement = tempfile::tempdir().unwrap();
        let (node, peer, relay, mut office, conversation, expected) =
            publication_fixture(root.path(), original.path());
        // Finish A. Interrupt B twice, first keeping the owner hot, then
        // displacing it. Finish B and check the newly saved completion.
        for turn in 0..5 {
            let mailbox = RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap();
            if turn == 1 {
                office = IndexedPostOffice::open_with_lease(
                    ProfileStorageLease::acquire(replacement.path()).unwrap(),
                    &replacement.path().join("relay.log"),
                    "pw",
                    DeviceIdentity::generate(),
                )
                .unwrap();
                // Bind first_seen before cancellation. A later transition from
                // an empty store cannot be attributed to a disconnected writer.
                let first = node.log.lock().unwrap().get(&expected[0]).unwrap().unwrap();
                office.ingest(mailbox.wrap(&first).unwrap()).unwrap();
            }
            let mut progress = OpaqueMailboxProgress::new_file_dispatch(
                &relay.public(),
                &peer,
                conversation,
                mailbox,
                None,
            );
            let (mut channel, server) = connection(&node, office.clone(), &relay).await;
            let interrupt = matches!(turn, 1 | 2);
            let done = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let done = node
                        .advance_incremental_mailbox(
                            &mut channel,
                            &mut progress,
                            &|| true,
                            RoundObservation::None,
                        )
                        .await
                        .unwrap()
                        .expect("incremental relay");
                    if done || (interrupt && progress.uploaded().len() >= 3) {
                        break done;
                    }
                }
            })
            .await
            .unwrap();
            assert_eq!(done, !interrupt);
            let rows: Vec<_> = progress.uploaded().iter().map(|pair| pair.0).collect();
            let wanted = match turn {
                0 => &expected[..],
                1 => &expected[..3],
                2 => &expected[3..6],
                3 => &expected[6..],
                _ => &expected[..0],
            };
            assert_eq!(rows, wanted, "turn {turn}");
            assert_eq!(state(&progress).receipt.completed.is_some(), done);
            drop(progress);
            drop(channel);
            let probes = server.await.unwrap();
            // B already holds the first row. Every missing row costs one
            // existence check and one independent confirmation after upload.
            if turn > 0 {
                assert_eq!(probes, [5, 6, 6, 0][turn - 1], "turn {turn}");
            }
            if turn == 2 {
                node.displace_history_uploads_for_test();
            }
        }
    }

    async fn interrupted_upload(scenario: Interruption) {
        let file_dispatch = matches!(
            scenario,
            Interruption::File
                | Interruption::ReplacedFileStore
                | Interruption::DisplacedFile
                | Interruption::DisplacedFileWithNewSource
                | Interruption::DisplacedFileWithReplacement
        );
        let replace_store = matches!(
            scenario,
            Interruption::ReplacedFileStore | Interruption::DisplacedFileWithReplacement
        );
        let evict_view = matches!(
            scenario,
            Interruption::DisplacedHistory
                | Interruption::DisplacedHistoryWithNewSource
                | Interruption::DisplacedFile
                | Interruption::DisplacedFileWithNewSource
                | Interruption::DisplacedFileWithReplacement
        );
        use crate::eventlog::sync::network::NetworkSyncStore;
        use crate::eventlog::{Event, EventKind};
        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let (node, peer, relay, mut office, conversation, mut expected) =
            publication_fixture(root.path(), relay_root.path());
        let replacement = tempfile::tempdir().unwrap();
        let mut accepted = Vec::new();
        for turn in 0..3 {
            let mailbox = RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap();
            if replace_store && turn == 2 {
                office = IndexedPostOffice::open_with_lease(
                    ProfileStorageLease::acquire(replacement.path()).unwrap(),
                    &replacement.path().join("relay.log"),
                    "pw",
                    DeviceIdentity::generate(),
                )
                .unwrap();
            }
            if file_dispatch && (turn == 0 || (replace_store && turn == 2)) {
                let first = node.log.lock().unwrap().get(&expected[0]).unwrap().unwrap();
                office.ingest(mailbox.wrap(&first).unwrap()).unwrap();
            }
            let mut progress = if file_dispatch {
                OpaqueMailboxProgress::new_file_dispatch(
                    &relay.public(),
                    &peer,
                    conversation,
                    mailbox,
                    None,
                )
            } else {
                OpaqueMailboxProgress::new_history_publication(
                    &relay.public(),
                    &peer,
                    conversation,
                    mailbox,
                )
            };
            let (mut channel, server) = connection(&node, office.clone(), &relay).await;
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while progress.uploaded().len() < 3 {
                    let done = node
                        .advance_incremental_mailbox(
                            &mut channel,
                            &mut progress,
                            &|| true,
                            RoundObservation::None,
                        )
                        .await
                        .unwrap();
                    assert!(done == Some(false) || progress.uploaded().len() == 3);
                }
            })
            .await
            .unwrap();
            accepted.extend(progress.uploaded().iter().map(|(inner, _)| *inner));
            drop(progress);
            drop(channel);
            server.await.unwrap();
            if evict_view && turn < 2 {
                // All four competing owners are live. The unfinished publication
                // has passed its protection deadline and yields the heavy view.
                let now = std::time::Instant::now() + UNFINISHED_IDLE;
                let generation = node.privacy.generation.load(Ordering::Acquire);
                let mut competing = Vec::new();
                let mut removed_history_view = false;
                for index in 0..MAX_VIEWS {
                    let (lease, retired) = node
                        .opaque_upload_cache
                        .lock()
                        .unwrap()
                        .acquire(&[index as u8], UploadScope::History, generation, now)
                        .unwrap();
                    removed_history_view |= retired
                        .as_ref()
                        .is_some_and(|entry| entry.lock().unwrap().view.is_some());
                    node.retire_mailbox_upload_entry(retired);
                    competing.push(lease);
                }
                assert!(removed_history_view);
                if turn == 1
                    && matches!(
                        scenario,
                        Interruption::DisplacedHistoryWithNewSource
                            | Interruption::DisplacedFileWithNewSource
                    )
                {
                    let event = Event::new(
                        &node.identity,
                        conversation,
                        10,
                        vec![expected[8]],
                        10,
                        0,
                        EventKind::Message,
                        vec![9; 32],
                    );
                    node.log.lock().unwrap().append_durable(event).unwrap();
                }
            }
        }
        if replace_store
            || matches!(
                scenario,
                Interruption::DisplacedHistoryWithNewSource
                    | Interruption::DisplacedFileWithNewSource
            )
        {
            expected.copy_within(0..3, 6);
        }
        assert_eq!(
            accepted, expected,
            "each new stream must start at the first unacknowledged row"
        );
    }

    async fn completed_round(
        node: &Node,
        office: IndexedPostOffice,
        relay: &DeviceIdentity,
        remote: &DeviceIdentity,
        conversation: ConversationId,
    ) -> (Receipt, Vec<u8>, usize) {
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mut progress = OpaqueMailboxProgress::new(
            &relay.public(),
            &remote.public(),
            Some(conversation),
            mailbox,
        );
        let (mut channel, task) = connection(node, office, relay).await;
        while !node
            .advance_opaque_mailbox(&mut channel, &mut progress)
            .await
            .unwrap()
        {}
        let receipt = state(&progress).receipt.clone();
        let key = state(&progress).key.clone();
        drop(progress);
        drop(channel);
        (receipt, key, task.await.unwrap())
    }

    #[tokio::test]
    async fn publication_rotation_uses_spare_reserve_before_replaying_history() {
        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let (node, peer, relay, office, conversation, expected) =
            publication_fixture(root.path(), relay_root.path());
        {
            let cache = node.opaque_receive_cache.lock().unwrap();
            for n in 0u64..511 {
                assert!(cache.put_checkpoint(&n.to_be_bytes(), b"receive").unwrap());
            }
        }
        // One primary slot remains for two independent publication scopes.
        // Lose the runtime receipts between requests, keeping wrapper IDs.
        let mut repeated = Vec::new();
        for pass in 0..4 {
            let mailbox = if pass % 2 == 0 {
                RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap()
            } else {
                RelayMailbox::federated(&node.identity, &peer).unwrap()
            };
            let mut progress = OpaqueMailboxProgress::new_history_publication(
                &relay.public(),
                &peer,
                conversation,
                mailbox,
            );
            let (mut channel, server) = connection(&node, office.clone(), &relay).await;
            HISTORY_METADATA_ROWS.with(|rows| rows.set(0));
            while !node
                .advance_opaque_mailbox(&mut channel, &mut progress)
                .await
                .unwrap()
            {}
            assert!(state(&progress).receipt.completed.is_some());
            let rows = HISTORY_METADATA_ROWS.with(|rows| rows.get());
            if pass < 2 {
                assert_eq!(
                    progress
                        .uploaded
                        .iter()
                        .map(|pair| pair.0)
                        .collect::<Vec<_>>(),
                    expected
                );
            }
            drop(progress);
            drop(channel);
            let probes = server.await.unwrap();
            if pass >= 2 {
                repeated.push((probes, rows));
            }
            node.opaque_upload_cache.lock().unwrap().clear();
        }
        assert_eq!(repeated, [(0, 0), (0, 0)], "(wire probes, history rows)");
        let cache = node.opaque_receive_cache.lock().unwrap();
        for n in 0u64..511 {
            assert_eq!(
                cache.get_checkpoint(&n.to_be_bytes()).unwrap().as_deref(),
                Some(b"receive".as_slice())
            );
        }
    }

    #[tokio::test]
    async fn completed_publication_skips_history_after_cold_lookup_with_full_receive_store() {
        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let (node, peer, relay, office, conversation, expected) =
            publication_fixture(root.path(), relay_root.path());
        {
            let cache = node.opaque_receive_cache.lock().unwrap();
            for n in 0u64..512 {
                assert!(cache.put_checkpoint(&n.to_be_bytes(), b"receive").unwrap());
            }
        }
        for pass in 0..2 {
            let mailbox = RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap();
            let mut progress = OpaqueMailboxProgress::new_history_publication(
                &relay.public(),
                &peer,
                conversation,
                mailbox,
            );
            let (mut channel, server) = connection(&node, office.clone(), &relay).await;
            HISTORY_METADATA_ROWS.with(|rows| rows.set(0));
            while !node
                .advance_opaque_mailbox(&mut channel, &mut progress)
                .await
                .unwrap()
            {}
            assert!(state(&progress).receipt.completed.is_some());
            let rows = HISTORY_METADATA_ROWS.with(|rows| rows.get());
            if pass == 0 {
                // The counter also includes selection preparation work.
                assert!(rows >= expected.len());
                assert_eq!(
                    progress
                        .uploaded
                        .iter()
                        .map(|pair| pair.0)
                        .collect::<Vec<_>>(),
                    expected
                );
            } else {
                assert_eq!(rows, 0);
            }
            let key = state(&progress).key.clone();
            drop(progress);
            drop(channel);
            server.await.unwrap();
            node.opaque_upload_cache.lock().unwrap().clear();
            let cache = node.opaque_receive_cache.lock().unwrap();
            assert!(cache.get_checkpoint(&key).unwrap().is_some());
            assert_eq!(
                cache.get_checkpoint(&0u64.to_be_bytes()).unwrap(),
                Some(b"receive".to_vec())
            );
        }
    }

    #[tokio::test]
    async fn completed_publication_survives_view_and_checkpoint_eviction() {
        use crate::eventlog::{Event, EventKind};
        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let (node, peer, relay, office, conversation, mut expected) =
            publication_fixture(root.path(), relay_root.path());

        for file in [false, true] {
            for turn in 0..3 {
                let mailbox = RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap();
                let mut progress = if file {
                    OpaqueMailboxProgress::new_file_dispatch(
                        &relay.public(),
                        &peer,
                        conversation,
                        mailbox,
                        None,
                    )
                } else {
                    OpaqueMailboxProgress::new_history_publication(
                        &relay.public(),
                        &peer,
                        conversation,
                        mailbox,
                    )
                };
                if turn == 2 {
                    let seq = expected.len() as u64 + 1;
                    let event = Event::new(
                        &node.identity,
                        conversation,
                        seq,
                        vec![*expected.last().unwrap()],
                        seq,
                        0,
                        EventKind::Message,
                        vec![7; 32],
                    );
                    expected.push(event.id);
                    node.log.lock().unwrap().append_durable(event).unwrap();
                }
                let (mut channel, server) = connection(&node, office.clone(), &relay).await;
                HISTORY_METADATA_ROWS.with(|rows| rows.set(0));
                while !node
                    .advance_opaque_mailbox(&mut channel, &mut progress)
                    .await
                    .unwrap()
                {}
                assert!(state(&progress).receipt.completed.is_some());
                let rows = HISTORY_METADATA_ROWS.with(|rows| rows.get());
                assert_eq!(
                    rows == 0,
                    turn == 1,
                    "file={file}, turn={turn}, rows={rows}"
                );
                let key = state(&progress).key.clone();
                drop(progress);
                drop(channel);
                server.await.unwrap();
                node.opaque_receive_cache
                    .lock()
                    .unwrap()
                    .remove_checkpoint(&key)
                    .unwrap();
                let mut competing = Vec::new();
                for index in 0..MAX_VIEWS {
                    let (lease, retired) = node
                        .opaque_upload_cache
                        .lock()
                        .unwrap()
                        .acquire(
                            &[index as u8],
                            UploadScope::History,
                            node.privacy.generation.load(Ordering::Acquire),
                            std::time::Instant::now(),
                        )
                        .unwrap();
                    node.retire_mailbox_upload_entry(retired);
                    competing.push(lease);
                }
                assert!(
                    !node
                        .opaque_upload_cache
                        .lock()
                        .unwrap()
                        .entries
                        .contains_key(&key)
                );
            }
        }
    }

    #[tokio::test]
    async fn pending_retry_releases_deferral_only_after_current_retained_proof() {
        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let (node, peer, relay, office, _, retained) =
            publication_fixture(root.path(), relay_root.path());
        node.cached_peer_snapshot_async().await.unwrap();
        node.set_post_office_permissions(false, true);
        let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
        let scope = mailbox.id();
        let mut progress = OpaqueMailboxProgress::new(&relay.public(), &peer, None, mailbox);
        let (mut channel, task) = connection(&node, office.clone(), &relay).await;
        node.advance_incremental_mailbox(
            &mut channel,
            &mut progress,
            &|| true,
            RoundObservation::None,
        )
        .await
        .unwrap();
        let id = EventId::new([42; 32]);
        progress.defer_event(id).unwrap();
        state_mut(&mut progress).receipt.pending.push(id);
        let before = office.state.body_read_counts();
        let held = node.opaque_body_requests.hold_body(scope, id);
        assert!(matches!(
            node.incremental_receive_one(
                &mut channel,
                &mut progress,
                id,
                ReceiveEntry::Retry,
                RoundObservation::None
            )
            .await,
            Err(session::SessionError::ResourceUnavailable)
        ));
        assert!(progress.deferred_events.contains(&id));
        assert_eq!(state(&progress).receipt.pending, vec![id]);
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .remember(scope, &[(id, retained[0])]);
        drop(held);
        node.incremental_receive_one(
            &mut channel,
            &mut progress,
            id,
            ReceiveEntry::Retry,
            RoundObservation::None,
        )
        .await
        .unwrap();
        assert!(state(&progress).receipt.pending.is_empty());
        assert!(!progress.deferred_events.contains(&id));
        assert_eq!(office.state.body_read_counts(), before);
        drop(channel);
        assert_eq!(task.await.unwrap(), 0);
    }

    #[tokio::test]
    async fn rotating_receive_cursors_avoid_reopening_idle_checkpoints() {
        use rusqlite::StatementStatus;
        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let (node, peer, _, _, _, _) = publication_fixture(root.path(), relay_root.path());
        let generation = node.privacy.generation.load(Ordering::Acquire);
        let scopes: [_; 3] = std::array::from_fn(|index| {
            let relay = DeviceIdentity::generate().public();
            let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
            let cursor = MailboxCursor {
                store_uuid: [index as u8; 16],
                conversation: mailbox.id(),
                epoch: 0,
                first_seen: None,
                revision: 0,
                after: 0,
                window: None,
            };
            let progress = OpaqueMailboxProgress::new(&relay, &peer, None, mailbox);
            (cache_key(&progress).unwrap(), cursor)
        });
        let take_runs = || {
            node.storage
                .database()
                .read(|c| {
                    Ok(
                        c.prepare_cached("SELECT value FROM opaque_checkpoints WHERE key=?1")?
                            .reset_status(StatementStatus::Run),
                    )
                })
                .unwrap()
        };
        let mut tick = std::time::Instant::now();
        let mut round = |generation| {
            let mut resumed = 0;
            for (key, cursor) in &scopes {
                tick += std::time::Duration::from_millis(1);
                let (lease, retired) = node
                    .opaque_upload_cache
                    .lock()
                    .unwrap()
                    .acquire(key, UploadScope::ReceiveOnly, generation, tick)
                    .unwrap();
                node.retire_mailbox_upload_entry(retired);
                let hot = lease.0.lock().unwrap().receipt.clone();
                let mut receipt = node
                    .load_mailbox_receipt_with_runtime(
                        key,
                        cursor.conversation,
                        MailboxIntent::Duplex,
                        hot,
                    )
                    .unwrap()
                    .receipt;
                if let Some(prior) = receipt.cursor.as_ref() {
                    assert_eq!(prior, cursor, "relay-local progress crossed scopes");
                    resumed += 1;
                }
                // Same in-memory progress as an empty completed delta.
                receipt.cursor = Some(cursor.clone());
                lease.0.lock().unwrap().receipt = Some(receipt);
            }
            resumed
        };
        take_runs();
        assert_eq!(round(generation), 0);
        assert_eq!(take_runs(), 3);
        let resumed: usize = (0..4).map(|_| round(generation)).sum();
        assert_eq!(take_runs(), 0, "repeat checkpoint queries");
        assert_eq!(resumed, 12);
        assert_eq!(
            node.opaque_upload_cache
                .lock()
                .unwrap()
                .receive_entries
                .len(),
            2
        );
        assert_eq!(round(generation.wrapping_add(1)), 0);
        assert_eq!(take_runs(), 3);
        node.opaque_upload_cache.lock().unwrap().clear();
        assert_eq!(round(generation), 0);
        assert_eq!(take_runs(), 3);
    }

    #[tokio::test]
    async fn incremental_receive_vacant_mailbox_preserves_durable_progress() {
        check_vacant_mailbox(false).await;
    }

    #[tokio::test]
    async fn incremental_receive_retired_mailbox_preserves_durable_progress() {
        check_vacant_mailbox(true).await;
    }

    async fn check_vacant_mailbox(retired: bool) {
        use crate::eventlog::sync::network::NetworkSyncStore;

        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let (node, peer, relay, office, _, retained) =
            publication_fixture(root.path(), relay_root.path());
        node.cached_peer_snapshot_async().await.unwrap();
        node.set_post_office_permissions(false, true);
        let poll = async |node: &Node, mailbox: RelayMailbox, prior: Option<&MailboxCursor>| {
            let mut progress = OpaqueMailboxProgress::new(&relay.public(), &peer, None, mailbox);
            let (mut channel, task) = connection(node, office.clone(), &relay).await;
            assert!(
                !node
                    .advance_opaque_mailbox(&mut channel, &mut progress)
                    .await
                    .unwrap()
            );
            // Negotiation loads the cursor before requesting the first delta.
            assert_eq!(state(&progress).receipt.cursor.as_ref(), prior);
            while !node
                .advance_opaque_mailbox(&mut channel, &mut progress)
                .await
                .unwrap()
            {}
            drop(channel);
            assert_eq!(task.await.unwrap(), 0);
            let active = state(&progress);
            (active.key.clone(), active.receipt.cursor.clone().unwrap())
        };

        // Put real receive progress first in the FIFO, then fill the other slots in one commit.
        let local = RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap();
        let event = node.log.lock().unwrap().get(&retained[0]).unwrap().unwrap();
        office.clone().ingest(local.wrap(&event).unwrap()).unwrap();
        let (old_key, old) = poll(&node, local, None).await;
        assert!(old.after > 0);
        node.storage
            .database()
            .transaction(|c| {
                c.execute_batch(
                    "WITH RECURSIVE pad(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM pad WHERE n<511)
                 INSERT INTO opaque_checkpoints(key,value) SELECT CAST(n AS BLOB),X'00' FROM pad;
                 UPDATE opaque_checkpoint_usage SET (records,bytes)=
                   (SELECT count(*),sum(length(key)+length(value)) FROM opaque_checkpoints)
                 WHERE bucket='opaque_checkpoints';",
                )?;
                Ok(())
            })
            .unwrap();

        let vacant = |node: &Node| RelayMailbox::federated(&node.identity, &peer).unwrap();
        if retired {
            let now = crate::postoffice::network::unix_now();
            let expired = vacant(&node).wrap(&event).unwrap();
            office
                .state
                .record(
                    &expired,
                    now - crate::postoffice::MAX_RELAY_AGE.as_secs(),
                    None,
                )
                .unwrap();
            for _ in 0..128 {
                if !office.state.next_work_at(now).unwrap().has_work() {
                    break;
                }
                office
                    .state
                    .maintenance_step_at(now, Default::default())
                    .unwrap();
            }
            assert!(!office.state.next_work_at(now).unwrap().has_work());
        }
        let (key, empty) = poll(&node, vacant(&node), None).await;
        assert_eq!((empty.first_seen, empty.after), (None, 0));
        assert_eq!(empty.epoch > 0, retired);
        assert_eq!(empty.revision > 0, retired);
        assert!(
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .get_checkpoint(&key)
                .unwrap()
                .is_none()
        );
        // Displace both heavy owners. Only the exact volatile cursor can
        // resume this scope because it never occupied a durable slot.
        let generation = node.privacy.generation.load(Ordering::Acquire);
        for slot in 0..MAX_RECEIVE_OWNERS {
            let (lease, retired) = node
                .opaque_upload_cache
                .lock()
                .unwrap()
                .acquire(
                    &[slot as u8],
                    UploadScope::ReceiveOnly,
                    generation,
                    std::time::Instant::now(),
                )
                .unwrap();
            node.retire_mailbox_upload_entry(retired);
            drop(lease);
        }
        assert!(
            !node
                .opaque_upload_cache
                .lock()
                .unwrap()
                .receive_entries
                .contains_key(&key)
        );
        let (_, warm) = poll(&node, vacant(&node), Some(&empty)).await;
        assert_eq!(warm, empty);
        node.opaque_upload_cache.lock().unwrap().clear();
        let (_, cold) = poll(&node, vacant(&node), None).await;
        assert_eq!(cold, empty);
        assert_eq!(
            node.mailbox_receive_cursor_for_test(&old_key, old.conversation),
            Some(old.after)
        );

        let event = node.log.lock().unwrap().get(&retained[1]).unwrap().unwrap();
        office
            .clone()
            .ingest(vacant(&node).wrap(&event).unwrap())
            .unwrap();
        let before = office.state.body_read_counts();
        let (_, arrived) = poll(&node, vacant(&node), Some(&empty)).await;
        let fetched = office.state.body_read_counts();
        assert_eq!(fetched.0, before.0 + 1);
        assert!(arrived.after > 0);
        assert_eq!(
            node.mailbox_receive_cursor_for_test(&key, arrived.conversation),
            Some(arrived.after)
        );

        let proof = node.historical_author(&peer.ed25519_pub).unwrap();
        let (ed, x) = node.identity.secret_bytes();
        let account = node.account.secret_bytes();
        drop(node);
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::from_secret_bytes(ed, x),
            Account::from_secret_bytes(account),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        node.set_post_office_permissions(false, true);
        let (_, reopened) = poll(&node, vacant(&node), Some(&arrived)).await;
        assert_eq!(reopened, arrived);
        assert_eq!(office.state.body_read_counts(), fetched);
    }

    #[tokio::test]
    async fn validated_cold_receipt_warms_existing_owner_without_writes() {
        use crate::eventlog::sync::network::NetworkSyncStore;
        use crate::eventlog::{Event, EventKind};

        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let remote_account = Account::generate();
        let proof =
            crate::discovery::Announce::new_with_account(&remote, &remote_account, "Remote", 47475);
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        node.set_post_office_permissions(true, true);
        let conversation = crate::node::conversation::dm_conversation_id(
            &node.identity.public(),
            &remote.public(),
        );
        let relay = DeviceIdentity::generate();
        let mut office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(relay_root.path()).unwrap(),
            &relay_root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let (receipt, key, _) =
            completed_round(&node, office.clone(), &relay, &remote, conversation).await;
        assert!(receipt.completed.is_some());
        // Outgoing per-file checkpoint churn must not discard this signed
        // receiver cursor and force a fresh reconciliation over the same Noise lane.
        for n in 0u64..520 {
            let mut publication = n.to_be_bytes().to_vec();
            publication.extend_from_slice(HISTORY_PUBLICATION_KEY_SUFFIX);
            assert!(
                node.opaque_receive_cache
                    .lock()
                    .unwrap()
                    .put_checkpoint(&publication, b"optional publication memo")
                    .unwrap()
            );
        }
        node.opaque_upload_cache.lock().unwrap().clear();
        let checkpoint = node
            .opaque_receive_cache
            .lock()
            .unwrap()
            .get_checkpoint(&key)
            .unwrap()
            .unwrap();
        // An interrupted read during a transient barrier failure must not
        // warm the cursorless fallback over a valid signed disk receipt.
        let barrier = root.path().join("events.log.opaque-receive");
        let unavailable = root.path().join("offline");
        std::fs::rename(&barrier, &unavailable).unwrap();
        {
            let mut progress = OpaqueMailboxProgress::new(
                &relay.public(),
                &remote.public(),
                Some(conversation),
                RelayMailbox::federated(&node.identity, &remote.public()).unwrap(),
            );
            let (mut channel, task) = connection(&node, office.clone(), &relay).await;
            assert_eq!(
                node.advance_incremental_mailbox(
                    &mut channel,
                    &mut progress,
                    &|| true,
                    RoundObservation::None
                )
                .await
                .unwrap(),
                Some(false)
            );
            assert!(state(&progress).receipt.cursor.is_none());
            assert!(matches!(
                state(&progress).retained_origin,
                RetainedOrigin::ReadError
            ));
            drop(channel);
            assert_eq!(task.await.unwrap(), 0);
        }
        std::fs::rename(unavailable, barrier).unwrap();
        let writes = node.storage.database().successful_write_commits();
        let parent_syncs =
            crate::storage::profile::publication::tests::PARENT_SYNCS.with(|count| count.get());
        HINT_OPEN_ATTEMPTS.with(|count| count.set(0));
        for round in 0..3 {
            // A fresh adapter and Noise channel, but the same bounded runtime owner.
            let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
            let mut progress = OpaqueMailboxProgress::new(
                &relay.public(),
                &remote.public(),
                Some(conversation),
                mailbox,
            );
            let (mut channel, task) = connection(&node, office.clone(), &relay).await;
            assert_eq!(
                node.advance_incremental_mailbox(
                    &mut channel,
                    &mut progress,
                    &|| true,
                    RoundObservation::None
                )
                .await
                .unwrap(),
                Some(false)
            );
            assert!(state(&progress).receipt == receipt);
            if round < 2 {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
                assert!(
                    node.advance_incremental_mailbox(
                        &mut channel,
                        &mut progress,
                        &|| true,
                        RoundObservation::None
                    )
                    .await
                    .is_err()
                );
            } else {
                node.save_mailbox_receipt(&mut progress).unwrap();
                drop(channel);
                assert_eq!(task.await.unwrap(), 0);
            }
            drop(progress);
            assert_eq!(
                HINT_OPEN_ATTEMPTS.with(|count| count.get()),
                1,
                "round {round}: unchanged validated receipt must not reopen its signature"
            );
            assert_eq!(node.storage.database().successful_write_commits(), writes);
            assert_eq!(
                crate::storage::profile::publication::tests::PARENT_SYNCS.with(|count| count.get()),
                parent_syncs,
                "unchanged initialization and save must not sync a directory"
            );
            assert!(
                node.opaque_receive_cache
                    .lock()
                    .unwrap()
                    .get_checkpoint(&key)
                    .unwrap()
                    .as_ref()
                    == Some(&checkpoint)
            );
            assert_eq!(node.opaque_upload_cache.lock().unwrap().observed_len(), 1);
        }
        // Warm the full protocol decision once, not just adapter initialization.
        // Every later iteration still opens a fresh Noise channel and completes
        // the actual receive/upload/confirmation owner against the real relay.
        let (mut channel, task) = connection(&node, office.clone(), &relay).await;
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let uploaded = node
            .opaque_mailbox_round_confirmed(
                &mut channel,
                &remote.public(),
                Some(conversation),
                mailbox,
                None,
                MailboxIntent::Duplex,
            )
            .await
            .unwrap();
        drop(channel);
        assert_eq!(task.await.unwrap(), 0);
        assert!(uploaded.is_empty());
        let warmed_checkpoint = node
            .opaque_receive_cache
            .lock()
            .unwrap()
            .get_checkpoint(&key)
            .unwrap()
            .unwrap();
        let database = node.storage.database();
        let main_before = database.main_write_stamp().unwrap().unwrap();
        let commits_before = database.successful_write_commits();
        for round in 0..3 {
            let (mut channel, task) = connection(&node, office.clone(), &relay).await;
            let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
            let uploaded = node
                .opaque_mailbox_round_confirmed(
                    &mut channel,
                    &remote.public(),
                    Some(conversation),
                    mailbox,
                    None,
                    MailboxIntent::Duplex,
                )
                .await
                .unwrap();
            drop(channel);
            assert_eq!(task.await.unwrap(), 0);
            assert!(uploaded.is_empty());
            assert_eq!(
                node.opaque_receive_cache
                    .lock()
                    .unwrap()
                    .get_checkpoint(&key)
                    .unwrap()
                    .as_ref(),
                Some(&warmed_checkpoint),
                "quiet complete round {round} must preserve exact signed checkpoint bytes"
            );
            assert!(
                main_before.unchanged_since(&database.main_write_stamp().unwrap().unwrap()),
                "quiet complete round {round} must not dirty MAIN transport hints"
            );
            assert_eq!(
                database.successful_write_commits(),
                commits_before,
                "quiet complete round {round} must not commit changed local rows"
            );
        }
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let profile = crate::node::profile::ProfilePayload::new(&remote_account, None, 1);
        let event = Event::new(
            &remote,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::Profile,
            crate::dm::seal(
                &remote,
                &node.identity.public().x25519_pub,
                &profile.encode(),
            )
            .unwrap(),
        );
        office.ingest(mailbox.wrap(&event).unwrap()).unwrap();
        assert!(!node.log.lock().unwrap().has(&event.id).unwrap());
        let (mut channel, server) = connection(&node, office, &relay).await;
        node.opaque_mailbox_round_confirmed(
            &mut channel,
            &remote.public(),
            Some(conversation),
            mailbox,
            None,
            MailboxIntent::Duplex,
        )
        .await
        .unwrap();
        drop(channel);
        server.await.unwrap();
        assert!(node.log.lock().unwrap().has(&event.id).unwrap());
    }

    #[tokio::test]
    async fn completed_repair_keeps_quiet_work_across_bounded_owner_eviction() {
        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let proof = crate::discovery::Announce::new_with_account(
            &remote,
            &Account::generate(),
            "Remote",
            47475,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let relay = DeviceIdentity::generate();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(relay_root.path()).unwrap(),
            &relay_root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let conversation = crate::node::conversation::dm_conversation_id(
            &node.identity.public(),
            &remote.public(),
        );
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let probe = OpaqueMailboxProgress::new(
            &relay.public(),
            &remote.public(),
            Some(conversation),
            mailbox,
        );
        let key = cache_key(&probe).unwrap();
        let (epoch, source) = node.mailbox_local_binding().unwrap();
        let runtime = node.opaque_receive_cache.lock().unwrap().session_epoch();
        let global_epoch = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .destructive_policy_revision()
            .unwrap();
        let owner = EventId::new([8; 32]);
        let cursor = MailboxCursor {
            store_uuid: [3; 16],
            conversation: probe.mailbox.id(),
            epoch: 4,
            first_seen: Some(10),
            revision: 8,
            after: 0,
            window: Some((20, 9)),
        };
        let receipt = Receipt {
            cursor: Some(cursor.clone()),
            pending: vec![owner],
            epoch,
            source_floor: source,
            runtime,
            session_only: false,
            session_rechecks: SessionRechecks::None,
            completed: None,
            sparse: None,
            dispatched: None,
            repair: Some(Repair {
                captured: cursor.clone(),
                witness: pending_repair_witness(&[owner]).0,
                active: true,
                scan: cursor,
                page: None,
                rewind: false,
                focus: None,
                conversation,
                local_epoch: 0,
                global_epoch: Some(global_epoch),
                owner,
                spent: [255; 32],
                scan_complete: false,
            }),
        };
        let sealed = node
            .seal_mailbox_hint(&key, bincode::serialize(&receipt).unwrap())
            .unwrap();
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .put_checkpoint(&key, &sealed)
            .unwrap();
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mut progress = OpaqueMailboxProgress::new(
            &relay.public(),
            &remote.public(),
            Some(conversation),
            mailbox,
        );
        let (mut channel, task) = connection(&node, office.clone(), &relay).await;
        assert_eq!(
            node.advance_incremental_mailbox(
                &mut channel,
                &mut progress,
                &|| true,
                RoundObservation::None
            )
            .await
            .unwrap(),
            Some(false)
        );
        // This fixture completes a synthetic attempt without a child GET;
        // retain the source observation captured before that attempt too.
        state_mut(&mut progress).repair_source = Some((epoch, source));
        node.hold_mailbox_repair_lease(&mut progress).unwrap();
        node.finish_mailbox_repair(&mut progress).unwrap();
        let completed = state(&progress).receipt.clone();
        let expected = completed.repair.clone().unwrap();
        assert!(!expected.active);
        assert_ne!(expected.spent, [0; 32]);
        drop(progress);
        drop(channel);
        assert_eq!(task.await.unwrap(), 0);
        // Exercise actual fixed-capacity admission eviction rather than clearing
        // the global cache and manufacturing a new Node runtime.
        for number in 0..MAX_VIEWS {
            let retired = {
                let mut cache = node.opaque_upload_cache.lock().unwrap();
                let (lease, retired) = cache
                    .acquire(
                        &[number as u8],
                        UploadScope::History,
                        0,
                        std::time::Instant::now(),
                    )
                    .unwrap();
                drop(lease);
                retired
            };
            node.retire_mailbox_upload_entry(retired);
        }
        assert!(
            !node
                .opaque_upload_cache
                .lock()
                .unwrap()
                .entries
                .contains_key(&key)
        );
        let writes = node.storage.database().successful_write_commits();
        HINT_OPEN_ATTEMPTS.with(|count| count.set(0));
        for _ in 0..8 {
            let loaded = node
                .load_mailbox_receipt_with_runtime(&key, probe.mailbox.id(), probe.intent, None)
                .unwrap()
                .receipt;
            assert!(
                loaded
                    .repair
                    .as_ref()
                    .is_some_and(|repair| !repair.active && repair.spent == expected.spent),
                "bounded heavy-owner eviction must not repeatedly forget completed same-runtime repair work"
            );
        }
        assert_eq!(node.storage.database().successful_write_commits(), writes);
        assert_eq!(
            HINT_OPEN_ATTEMPTS.with(|count| count.get()),
            1,
            "eight durable reads of the same sealed receipt need one signature verification"
        );
        let original = node
            .opaque_receive_cache
            .lock()
            .unwrap()
            .get_checkpoint(&key)
            .unwrap()
            .unwrap();
        assert!(
            node.open_receipt_hint(b"another mailbox", &original)
                .is_none()
        );
        for variant in 0..5 {
            let mut changed = completed.clone();
            match variant {
                0 => changed.runtime = changed.runtime.map(|byte| byte ^ 255),
                1 => changed.repair.as_mut().unwrap().witness[0] ^= 1,
                2 => changed.epoch += 1,
                _ => {}
            }
            let mut bytes = node
                .seal_mailbox_hint(&key, bincode::serialize(&changed).unwrap())
                .unwrap();
            if variant == 3 {
                bytes[0] ^= 255;
            } else if variant == 4 {
                *bytes.last_mut().unwrap() ^= 1;
            }
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .put_checkpoint(&key, &bytes)
                .unwrap();
            let loaded = node
                .load_mailbox_receipt_with_runtime(&key, probe.mailbox.id(), probe.intent, None)
                .unwrap()
                .receipt;
            assert!(
                loaded.repair.is_none(),
                "changed or corrupt evidence {variant} must recover normally"
            );
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .put_checkpoint(&key, &original)
                .unwrap();
            assert!(
                node.load_mailbox_receipt_with_runtime(
                    &key,
                    probe.mailbox.id(),
                    probe.intent,
                    None
                )
                .unwrap()
                .receipt
                .repair
                .is_some()
            );
        }
        // A same-generation invalidation can run after authentication, before
        // warming an empty cold owner. It must fence that stale completion too.
        let weak = Arc::downgrade(&node);
        let invalidated = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = invalidated.clone();
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
            if phase == "mailbox_receipt_before_warm" {
                weak.upgrade()
                    .unwrap()
                    .opaque_upload_cache
                    .lock()
                    .unwrap()
                    .clear_receive_repair_leases();
                observed.store(true, Ordering::Release);
            }
        }));
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mut progress = OpaqueMailboxProgress::new(
            &relay.public(),
            &remote.public(),
            Some(conversation),
            mailbox,
        );
        let (mut channel, task) = connection(&node, office, &relay).await;
        let result = node
            .advance_incremental_mailbox(
                &mut channel,
                &mut progress,
                &|| true,
                RoundObservation::None,
            )
            .await;
        *node.account_client_test_hook.lock().unwrap() = None;
        let retained = node
            .opaque_upload_cache
            .lock()
            .unwrap()
            .entries
            .get(&key)
            .unwrap()
            .clone();
        let stale_repair_restored = retained
            .lock()
            .unwrap()
            .receipt
            .as_ref()
            .is_some_and(|r| r.repair.is_some());
        drop(progress);
        drop(channel);
        assert_eq!(task.await.unwrap(), 0);
        assert!(invalidated.load(Ordering::Acquire));
        assert!(
            !stale_repair_restored,
            "cold warming must not restore work cleared after its validation"
        );
        assert!(matches!(
            result,
            Err(session::SessionError::Store(LogError::StaleCursor))
        ));
    }

    #[tokio::test]
    async fn cold_repair_receipt_warming_preserves_live_owner_spent_progress() {
        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let proof = crate::discovery::Announce::new_with_account(
            &remote,
            &Account::generate(),
            "Remote",
            47475,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let relay = DeviceIdentity::generate();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(relay_root.path()).unwrap(),
            &relay_root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let conversation = crate::node::conversation::dm_conversation_id(
            &node.identity.public(),
            &remote.public(),
        );
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let probe = OpaqueMailboxProgress::new(
            &relay.public(),
            &remote.public(),
            Some(conversation),
            mailbox,
        );
        let key = cache_key(&probe).unwrap();
        let (epoch, source) = node.mailbox_local_binding().unwrap();
        let runtime = node.opaque_receive_cache.lock().unwrap().session_epoch();
        let global_epoch = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .destructive_policy_revision()
            .unwrap();
        let owner = EventId::new([8; 32]);
        let cursor = MailboxCursor {
            store_uuid: [3; 16],
            conversation: probe.mailbox.id(),
            epoch: 4,
            first_seen: Some(10),
            revision: 8,
            after: 0,
            window: Some((20, 9)),
        };
        let receipt = Receipt {
            cursor: Some(cursor.clone()),
            pending: vec![owner],
            epoch,
            source_floor: source,
            runtime,
            session_only: false,
            session_rechecks: SessionRechecks::None,
            completed: None,
            sparse: None,
            dispatched: None,
            repair: Some(Repair {
                captured: cursor.clone(),
                witness: pending_repair_witness(&[owner]).0,
                active: true,
                scan: cursor,
                page: None,
                rewind: false,
                focus: None,
                conversation,
                local_epoch: 0,
                global_epoch: Some(global_epoch),
                owner,
                spent: [255; 32],
                scan_complete: false,
            }),
        };
        let sealed = node
            .seal_mailbox_hint(&key, bincode::serialize(&receipt).unwrap())
            .unwrap();
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .put_checkpoint(&key, &sealed)
            .unwrap();
        HINT_OPEN_ATTEMPTS.with(|count| count.set(0));
        let mut writes = None;
        let mut expected_spent = None;
        for round in 0..3 {
            let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
            let mut progress = OpaqueMailboxProgress::new(
                &relay.public(),
                &remote.public(),
                Some(conversation),
                mailbox,
            );
            let (mut channel, task) = connection(&node, office.clone(), &relay).await;
            assert_eq!(
                node.advance_incremental_mailbox(
                    &mut channel,
                    &mut progress,
                    &|| true,
                    RoundObservation::None
                )
                .await
                .unwrap(),
                Some(false)
            );
            let repair = state(&progress).receipt.repair.as_ref().unwrap();
            assert_eq!(repair.spent, expected_spent.unwrap_or([0; 32]));
            // This actual lease, not hint bytes, owns compaction protection.
            node.hold_mailbox_repair_lease(&mut progress).unwrap();
            if round == 0 {
                let pending = state(&progress).receipt.pending.clone();
                let repair = state_mut(&mut progress).receipt.repair.as_mut().unwrap();
                repair.mark_spent(&pending, owner);
                expected_spent = Some(repair.spent);
                assert_ne!(repair.spent, [0; 32]);
            }
            node.save_mailbox_receipt(&mut progress).unwrap();
            let actual_writes = node.storage.database().successful_write_commits();
            if let Some(writes) = writes {
                assert_eq!(
                    actual_writes, writes,
                    "hot repair progress must not be repaid and persisted"
                );
            } else {
                writes = Some(actual_writes);
            }
            drop(progress);
            drop(channel);
            assert_eq!(task.await.unwrap(), 0);
            assert_eq!(HINT_OPEN_ATTEMPTS.with(|count| count.get()), 1);
        }
        // Maintenance is allowed to rewind even a busy owner. Fence a receipt
        // captured before that same-generation rewind from restoring old work.
        let generation = node.privacy.generation.load(Ordering::Acquire);
        {
            let owner = node
                .opaque_upload_cache
                .lock()
                .unwrap()
                .entries
                .get(&key)
                .unwrap()
                .clone();
            let mut entry = owner.lock().unwrap();
            assert!(entry.repair_lease.is_some());
            entry.repair_progress = std::time::Instant::now() - std::time::Duration::from_secs(31);
            entry
                .receipt
                .as_mut()
                .unwrap()
                .repair
                .as_mut()
                .unwrap()
                .scan
                .after = 7;
        }
        let rewound = Arc::new(Mutex::new(None));
        let observed = rewound.clone();
        let weak = Arc::downgrade(&node);
        let hook_key = key.clone();
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, stage| {
            if stage != "mailbox_receipt_before_warm" {
                return;
            }
            let node = weak.upgrade().unwrap();
            let mut cache = node.opaque_upload_cache.lock().unwrap();
            cache.clear_stale_receive_repair_leases(generation);
            let entry = cache.entries.get(&hook_key).unwrap().lock().unwrap();
            assert!(entry.active_leases != 0);
            assert!(entry.repair_lease.is_none());
            let receipt = entry.receipt.clone().unwrap();
            let repair = receipt.repair.as_ref().unwrap();
            assert_eq!(repair.scan.after, 0);
            assert_eq!(repair.spent, [0; 32]);
            *observed.lock().unwrap() = Some(receipt);
        }));
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mut progress = OpaqueMailboxProgress::new(
            &relay.public(),
            &remote.public(),
            Some(conversation),
            mailbox,
        );
        let (mut channel, task) = connection(&node, office, &relay).await;
        let result = node
            .advance_incremental_mailbox(
                &mut channel,
                &mut progress,
                &|| true,
                RoundObservation::None,
            )
            .await;
        *node.account_client_test_hook.lock().unwrap() = None;
        let owner = node
            .opaque_upload_cache
            .lock()
            .unwrap()
            .entries
            .get(&key)
            .unwrap()
            .clone();
        let (receipt, has_repair_lease, busy) = {
            let entry = owner.lock().unwrap();
            (
                entry.receipt.clone(),
                entry.repair_lease.is_some(),
                entry.active_leases != 0,
            )
        };
        let expected = rewound.lock().unwrap().clone();
        // Failure must not poison a guard that Lease::drop needs for cleanup.
        assert!(
            receipt == expected,
            "warming must preserve the maintenance rewind"
        );
        assert!(!has_repair_lease);
        assert!(
            !busy,
            "stale initialization must release its acquired owner"
        );
        assert!(matches!(
            result,
            Err(session::SessionError::Store(LogError::StaleCursor))
        ));
        drop(progress);
        drop(channel);
        assert_eq!(task.await.unwrap(), 0);
    }

    #[tokio::test]
    async fn cold_receipt_runtime_normalization_preserves_validation_and_repair_reset() {
        use crate::storage::database::observations::READ_GUARDS;
        let root = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let proof = crate::discovery::Announce::new_with_account(
            &remote,
            &Account::generate(),
            "Remote",
            47475,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = ConversationId::new([5; 32]);
        let (epoch, source) = node.mailbox_local_binding().unwrap();
        let runtime = node.opaque_receive_cache.lock().unwrap().session_epoch();
        let old_runtime = runtime.map(|byte| byte ^ 255);
        let owner = EventId::new([8; 32]);
        let cursor = MailboxCursor {
            store_uuid: [3; 16],
            conversation,
            epoch: 4,
            first_seen: Some(10),
            revision: 8,
            after: 0,
            window: Some((20, 9)),
        };
        let base = Receipt {
            cursor: Some(cursor.clone()),
            pending: vec![owner],
            epoch,
            source_floor: source,
            runtime: old_runtime,
            session_only: false,
            session_rechecks: SessionRechecks::None,
            completed: None,
            sparse: None,
            dispatched: None,
            repair: Some(Repair {
                captured: cursor.clone(),
                witness: [7; 32],
                active: true,
                scan: cursor,
                page: None,
                rewind: false,
                focus: None,
                conversation,
                local_epoch: epoch,
                global_epoch: None,
                owner,
                spent: [255; 32],
                scan_complete: false,
            }),
        };
        for variant in 0..5 {
            let key = [variant];
            let mut receipt = base.clone();
            match variant {
                1 => receipt.session_only = true,
                2 => receipt.epoch += 1,
                3 => receipt.source_floor += 1,
                4 => receipt.repair.as_mut().unwrap().active = false,
                _ => {}
            }
            let sealed = node
                .seal_mailbox_hint(&key, bincode::serialize(&receipt).unwrap())
                .unwrap();
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .put_checkpoint(&key, &sealed)
                .unwrap();
            let before = READ_GUARDS.get();
            let loaded = node
                .load_mailbox_receipt_with_runtime(&key, conversation, MailboxIntent::Duplex, None)
                .unwrap()
                .receipt;
            if variant == 0 {
                assert_eq!(
                    READ_GUARDS.get() - before,
                    1,
                    "cold receipt and local revisions"
                );
            }
            assert_eq!(loaded.runtime, runtime);
            if matches!(variant, 1..=3) {
                assert!(
                    loaded.cursor.is_none(),
                    "invalid durable receipt must not be normalized into validity"
                );
                assert!(loaded.pending.is_empty());
                assert!(loaded.repair.is_none());
            } else {
                assert!(loaded.cursor == base.cursor);
                if variant == 4 {
                    assert!(loaded.repair.is_none());
                } else {
                    let repair = loaded.repair.unwrap();
                    assert!(repair.active);
                    assert_eq!(repair.spent, [0; 32]);
                    assert!(repair.scan == base.repair.as_ref().unwrap().scan);
                }
            }
        }
    }

    #[tokio::test]
    async fn pending_children_cannot_consume_each_others_finite_repair_window() {
        assert_pending_children_repair_ownership(false).await;
    }

    #[tokio::test]
    async fn pending_children_prioritize_active_owner_without_stealing_its_page() {
        assert_pending_children_repair_ownership(true).await;
    }

    async fn assert_pending_children_repair_ownership(active_b: bool) {
        use crate::eventlog::sync::network::NetworkSyncStore;
        let root = tempfile::tempdir().unwrap();
        let relay_root = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let account = Account::generate();
        let proof =
            crate::discovery::Announce::new_with_account(&remote, &account, "Remote", 47475);
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        node.set_post_office_permissions(false, true);
        let relay = DeviceIdentity::generate();
        let mut office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(relay_root.path()).unwrap(),
            &relay_root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let conversation = crate::node::conversation::dm_conversation_id(
            &node.identity.public(),
            &remote.public(),
        );
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mut profiles = Vec::new();
        for revision in 1..=12 {
            let payload = crate::node::profile::ProfilePayload::new(&account, None, revision);
            let event = Event::new(
                &remote,
                conversation,
                revision,
                vec![],
                revision,
                0,
                EventKind::Profile,
                crate::dm::seal(
                    &remote,
                    &node.identity.public().x25519_pub,
                    &payload.encode(),
                )
                .unwrap(),
            );
            profiles.push(event.id);
            office.ingest(mailbox.wrap(&event).unwrap()).unwrap();
        }
        let (mut channel, task) = connection(&node, office.clone(), &relay).await;
        let mut progress = OpaqueMailboxProgress::new(
            &relay.public(),
            &remote.public(),
            None,
            RelayMailbox::federated(&node.identity, &remote.public()).unwrap(),
        );
        while !node
            .advance_opaque_mailbox(&mut channel, &mut progress)
            .await
            .unwrap()
        {}
        let key = state(&progress).key.clone();
        drop(progress);
        drop(channel);
        task.await.unwrap();
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .compact_superseded_profiles(&conversation)
                .unwrap(),
            10
        );
        let parent_b = profiles[9];
        assert!(!node.log.lock().unwrap().has(&parent_b).unwrap());
        let child_a = Event::new(
            &remote,
            conversation,
            13,
            vec![EventId::new([249; 32])],
            13,
            0,
            EventKind::Message,
            vec![13; 128],
        );
        let child_b = Event::new(
            &remote,
            conversation,
            14,
            vec![parent_b],
            14,
            0,
            EventKind::Message,
            vec![14; 128],
        );
        let outer_a = mailbox.wrap(&child_a).unwrap();
        let outer_b = mailbox.wrap(&child_b).unwrap();
        office.ingest(outer_a.clone()).unwrap();
        office.ingest(outer_b.clone()).unwrap();
        let wrapper_key = hint_key(mailbox.id(), parent_b);
        assert!(
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .put_wrapper_hint(&wrapper_key, b"unavailable parent mapping")
                .unwrap()
        );
        node.storage.database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER fail_pending_wrapper_insert BEFORE INSERT ON opaque_wrapper_ids BEGIN SELECT RAISE(ABORT,'optional wrapper hint unavailable'); END;
                CREATE TRIGGER fail_pending_wrapper_update BEFORE UPDATE ON opaque_wrapper_ids BEGIN SELECT RAISE(ABORT,'optional wrapper hint unavailable'); END;")?;
            Ok(())
        }).unwrap();
        // This signed state is reachable after an earlier interrupted B repair:
        // both wrappers are durable pending intent, and their finite IDs have
        // already been received. Neither child has been admitted.
        let mut receipt = node.load_mailbox_receipt(&key, mailbox.id()).unwrap();
        receipt.cursor = Some(
            office
                .mailbox_delta_page(&mailbox.id(), None, 64)
                .unwrap()
                .cursor,
        );
        receipt.pending = vec![outer_a.id, outer_b.id];
        receipt.repair = if active_b {
            let page = office.mailbox_delta_page(&mailbox.id(), None, 64).unwrap();
            let mut scan = page.cursor.clone();
            scan.after = 0;
            scan.window = Some((page.cursor.after, page.cursor.revision));
            let (local_epoch, global_epoch) = {
                let log = node.log.lock().unwrap();
                let repository = log.repository().unwrap();
                (
                    repository
                        .conversation_destructive_epoch(&conversation)
                        .unwrap(),
                    repository.destructive_policy_revision().unwrap(),
                )
            };
            Some(Repair {
                captured: page.cursor.clone(),
                witness: pending_repair_witness(&receipt.pending).0,
                active: true,
                scan,
                page: Some(RepairPage {
                    cursor: page.cursor,
                    ids: page.ids,
                    next: 9,
                    complete: true,
                }),
                rewind: false,
                focus: None,
                conversation,
                local_epoch,
                global_epoch: Some(global_epoch),
                owner: outer_b.id,
                spent: [0; 32],
                scan_complete: false,
            })
        } else {
            None
        };
        let signed = node
            .seal_mailbox_hint(&key, bincode::serialize(&receipt).unwrap())
            .unwrap();
        assert!(
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .put_checkpoint(&key, &signed)
                .unwrap()
        );
        node.opaque_upload_cache.lock().unwrap().clear();
        let (mut channel, task) = connection(&node, office.clone(), &relay).await;
        let mut progress = OpaqueMailboxProgress::new(
            &relay.public(),
            &remote.public(),
            None,
            RelayMailbox::federated(&node.identity, &remote.public()).unwrap(),
        );
        let mut cut_after_a = false;
        for _ in 0..8 {
            node.advance_opaque_mailbox(&mut channel, &mut progress)
                .await
                .unwrap();
            if state(&progress)
                .receipt
                .repair
                .as_ref()
                .is_some_and(|repair| !repair.active)
            {
                if active_b {
                    assert!(
                        node.log.lock().unwrap().has(&child_b.id).unwrap(),
                        "the active child must advance first using its own saved page and required parents"
                    );
                    assert!(!node.log.lock().unwrap().has(&child_a.id).unwrap());
                    drop(progress);
                    drop(channel);
                    task.await.unwrap();
                    return;
                }
                assert!(state(&progress).receipt.pending.contains(&outer_a.id));
                assert!(state(&progress).receipt.pending.contains(&outer_b.id));
                cut_after_a = true;
                break;
            }
        }
        assert!(
            cut_after_a,
            "the fixture must interrupt after A's failed finite scan, before B retry"
        );
        assert!(!node.log.lock().unwrap().has(&child_b.id).unwrap());
        drop(progress);
        drop(channel);
        task.await.unwrap();
        let (mut channel, task) = connection(&node, office, &relay).await;
        let mut progress =
            OpaqueMailboxProgress::new(&relay.public(), &remote.public(), None, mailbox);
        let mut finished = false;
        for _ in 0..16 {
            if node
                .advance_opaque_mailbox(&mut channel, &mut progress)
                .await
                .unwrap()
            {
                finished = true;
                break;
            }
        }
        assert!(
            finished,
            "the fresh finite round must complete without a protocol/setup failure"
        );
        assert!(
            node.log.lock().unwrap().has(&child_b.id).unwrap(),
            "A's failed repair cannot spend B's window or discard B's only recoverable parent mapping"
        );
        assert!(!node.log.lock().unwrap().has(&child_a.id).unwrap());
        drop(progress);
        drop(channel);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn completion_does_not_promote_new_append_or_cancelled_final_probe() {
        use crate::eventlog::sync::network::NetworkSyncStore;
        for cancel in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let relay_root = tempfile::tempdir().unwrap();
            let remote = DeviceIdentity::generate();
            let proof = crate::discovery::Announce::new_with_account(
                &remote,
                &Account::generate(),
                "Remote",
                47475,
            );
            let (node, _, _) = crate::node::test_support::node_with_files(
                root.path(),
                DeviceIdentity::generate(),
                Account::generate(),
                &proof,
            );
            let conversation = crate::node::conversation::dm_conversation_id(
                &node.identity.public(),
                &remote.public(),
            );
            let mut previous = None;
            for seq in 1..=32 {
                let event = Event::new(
                    &node.identity,
                    conversation,
                    seq,
                    previous.into_iter().collect(),
                    seq,
                    0,
                    EventKind::Message,
                    vec![7; 128],
                );
                previous = Some(event.id);
                node.log.lock().unwrap().append_durable(event).unwrap();
            }
            while !node
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .prepare_kind_metadata_step(
                    crate::eventlog::sync::network::PreparationBudget::default(),
                )
                .unwrap()
                .ready
            {}
            let relay = DeviceIdentity::generate();
            let office = IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(relay_root.path()).unwrap(),
                &relay_root.path().join("relay.log"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap();
            let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
            let mut progress = OpaqueMailboxProgress::new(
                &relay.public(),
                &remote.public(),
                Some(conversation),
                mailbox,
            );
            let (mut channel, task) = connection(&node, office.clone(), &relay).await;
            for _ in 0..2048 {
                assert!(
                    !node
                        .advance_opaque_mailbox(&mut channel, &mut progress)
                        .await
                        .unwrap()
                );
                if state(&progress).final_probe {
                    break;
                }
            }
            assert!(state(&progress).final_probe);
            assert!(
                state(&progress).receipt.completed.is_none(),
                "upload acknowledgments alone must not publish completion before the final probe"
            );
            let tail = Event::new(
                &node.identity,
                conversation,
                33,
                previous.into_iter().collect(),
                33,
                0,
                EventKind::Message,
                vec![8; 128],
            );
            node.log.lock().unwrap().append_durable(tail).unwrap();
            if !cancel {
                while !node
                    .advance_opaque_mailbox(&mut channel, &mut progress)
                    .await
                    .unwrap()
                {}
                assert!(
                    state(&progress).receipt.completed.is_none(),
                    "a finite old prefix cannot be qualified with a newly appended source stamp"
                );
            }
            drop(progress);
            drop(channel);
            task.await.unwrap();
            let mut converged = false;
            // Cancellation before the creation probe can legitimately reset
            // transport rank and finish the retained old finite window first.
            // A later operation resumes its append tail; no partial prefix may
            // qualify the new source as complete in the meantime.
            for _ in 0..3 {
                let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
                let mut progress = OpaqueMailboxProgress::new(
                    &relay.public(),
                    &remote.public(),
                    Some(conversation),
                    mailbox,
                );
                let (mut channel, task) = connection(&node, office.clone(), &relay).await;
                while !node
                    .advance_opaque_mailbox(&mut channel, &mut progress)
                    .await
                    .unwrap()
                {}
                let view = office.open_view(&progress.mailbox.id()).unwrap();
                let count = office.metadata(&view).unwrap().count;
                let completed = state(&progress).receipt.completed.is_some();
                if count < 33 {
                    assert!(
                        !completed,
                        "an old finite prefix cannot qualify the missing new tail"
                    );
                }
                converged = count == 33 && completed;
                drop(progress);
                drop(channel);
                task.await.unwrap();
                if converged {
                    break;
                }
            }
            assert!(
                converged,
                "bounded fresh operations must upload and qualify the appended tail"
            );

            for no_prior in [false, true] {
                if no_prior {
                    node.set_post_office_permissions(true, false);
                }
                let (mut receipt, key, _) =
                    completed_round(&node, office.clone(), &relay, &remote, conversation).await;
                assert!(receipt.completed.is_some());
                if no_prior {
                    // Same incarnation, but the observed source has rolled back
                    // below the outgoing proof even without a receive cursor.
                    receipt.cursor = None;
                    let completed = receipt.completed.as_mut().unwrap();
                    completed.upper += 1_000_000;
                    completed.revision += 1_000_000;
                } else {
                    // A future receive cursor is rejected with reset=true even
                    // though UUID, destructive epoch and first_seen all match.
                    let cursor = receipt.cursor.as_mut().unwrap();
                    cursor.after += 1_000_000;
                    cursor.revision += 1_000_000;
                    cursor.window = None;
                }
                let signed = node
                    .seal_mailbox_hint(&key, bincode::serialize(&receipt).unwrap())
                    .unwrap();
                node.opaque_receive_cache
                    .lock()
                    .unwrap()
                    .put_checkpoint(&key, &signed)
                    .unwrap();
                node.opaque_upload_cache.lock().unwrap().clear();
                let (restored, _, custody) =
                    completed_round(&node, office.clone(), &relay, &remote, conversation).await;
                assert!(
                    custody >= 33,
                    "same-binding cursor or outgoing-floor rollback must requalify custody"
                );
                assert!(restored.completed.is_some());
                let (_, _, custody) =
                    completed_round(&node, office.clone(), &relay, &remote, conversation).await;
                assert_eq!(
                    custody, 0,
                    "the repaired proof must return to bounded quiet probes"
                );
                if no_prior {
                    let proof = restored.completed;
                    let mailbox =
                        RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
                    let unrelated = Event::new(
                        &node.identity,
                        ConversationId::new([211; 32]),
                        1,
                        vec![],
                        1,
                        0,
                        EventKind::Message,
                        vec![9; 128],
                    );
                    office
                        .clone()
                        .ingest(mailbox.wrap(&unrelated).unwrap())
                        .unwrap();
                    let (grown, _, custody) =
                        completed_round(&node, office.clone(), &relay, &remote, conversation).await;
                    assert_eq!(
                        custody, 0,
                        "ordinary remote growth must preserve outgoing qualification"
                    );
                    assert!(
                        grown.completed == proof,
                        "quiet remote growth must not rewrite a sufficient completed-upload proof"
                    );
                }
            }

            // Force the compact-only path, then retire privacy authority while
            // its exact target selection yields between bounded turns.
            node.opaque_upload_cache.lock().unwrap().clear();
            let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
            let mut progress = OpaqueMailboxProgress::new(
                &relay.public(),
                &remote.public(),
                Some(conversation),
                mailbox,
            );
            let (mut channel, task) = connection(&node, office.clone(), &relay).await;
            while !node
                .advance_opaque_mailbox(&mut channel, &mut progress)
                .await
                .unwrap()
            {}
            assert!(state(&progress).lease.0.lock().unwrap().view.is_none());
            let proof = state(&progress).receipt.completed.clone().unwrap();
            let (target, outer) = proof.targets[0];
            HISTORY_METADATA_ROWS.with(|rows| rows.set(0));
            let writes = node
                .storage
                .database()
                .read(|c| Ok(c.total_changes()))
                .unwrap();
            assert_eq!(
                node.resolve_opaque_confirmation(&mut progress, target, &|| true)
                    .await
                    .unwrap(),
                Some(outer)
            );
            assert!(state(&progress).lease.0.lock().unwrap().view.is_none());
            assert_eq!(HISTORY_METADATA_ROWS.with(|rows| rows.get()), 0);
            assert_eq!(
                node.storage
                    .database()
                    .read(|c| Ok(c.total_changes()))
                    .unwrap(),
                writes,
                "a qualified hit must perform no SQL writes"
            );
            let floor = state(&progress).remote_floor;
            state_mut(&mut progress).remote_floor = Some((0, 0));
            // This proof establishes current local selection, not relay custody.
            // A remote rollback still requires the caller's fresh durable-HAVE,
            // but must not rebuild unchanged local membership.
            assert_eq!(
                node.resolve_opaque_confirmation(&mut progress, target, &|| true)
                    .await
                    .unwrap(),
                Some(outer)
            );
            assert!(state(&progress).lease.0.lock().unwrap().view.is_none());
            assert_eq!(HISTORY_METADATA_ROWS.with(|rows| rows.get()), 0);
            assert_eq!(
                node.storage
                    .database()
                    .read(|c| Ok(c.total_changes()))
                    .unwrap(),
                writes
            );
            assert!(state(&progress).receipt.completed.as_ref() == Some(&proof));
            state_mut(&mut progress).remote_floor = floor;
            // An evicted target must prove membership again. Only the first
            // request needs to open its authenticated on-disk mapping.
            let mailbox = progress.mailbox.id();
            let (evicted, mapped) = *proof.targets.last().unwrap();
            assert!(node.remember_wrapper_id(mailbox, evicted, mapped));
            node.opaque_upload_cache.lock().unwrap().history_wrappers = HistoryWrappers::default();
            for opens in [1, 0] {
                let receipt = &mut state_mut(&mut progress).receipt;
                assert_eq!(
                    receipt.completed.as_mut().unwrap().targets.pop(),
                    Some((evicted, mapped))
                );
                HINT_OPEN_ATTEMPTS.set(0);
                assert_eq!(
                    node.resolve_opaque_confirmation(&mut progress, evicted, &|| true)
                        .await
                        .unwrap(),
                    Some(mapped)
                );
                assert_eq!(HINT_OPEN_ATTEMPTS.get(), opens);
                assert!(state(&progress).receipt.completed.as_ref() == Some(&proof));
            }
            let unselected = EventId::new([254; 32]);
            node.remember_upload_wrapper(mailbox, unselected, mapped);
            assert_eq!(
                node.resolve_opaque_confirmation(&mut progress, unselected, &|| true)
                    .await
                    .unwrap(),
                None,
                "a warm mapping must not grant selection"
            );
            state(&progress).lease.0.lock().unwrap().view = None;
            node.log
                .lock()
                .unwrap()
                .append_durable(Event::new(
                    &node.identity,
                    conversation,
                    34,
                    vec![],
                    34,
                    0,
                    EventKind::Message,
                    vec![9; 128],
                ))
                .unwrap();
            let mut invalid =
                Box::pin(node.resolve_opaque_confirmation(&mut progress, target, &|| true));
            assert!(
                futures_util::poll!(invalid.as_mut()).is_pending(),
                "a changed local history stamp must not reuse target membership"
            );
            drop(invalid);
            assert!(state(&progress).receipt.completed.as_ref() == Some(&proof));
            state(&progress).lease.0.lock().unwrap().view = None;
            let mut prepare = Box::pin(node.resolve_opaque_confirmation(
                &mut progress,
                EventId::new([255; 32]),
                &|| true,
            ));
            assert!(futures_util::poll!(prepare.as_mut()).is_pending());
            node.privacy
                .generation
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            assert!(
                matches!(prepare.await, Err(session::SessionError::UnexpectedMessage)),
                "privacy retirement must reject target preparation resumed after a yield"
            );
            drop(progress);
            drop(channel);
            task.await.unwrap();
        }
    }
}
