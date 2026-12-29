//! Selected signed file consent and direct observations on the participant DB.
use super::{MAGIC, Record};
use crate::{
    eventlog::{Event, EventId, LogError},
    identity::{account::AccountPublic, device::PublicIdentity},
    node::{
        ReceiveDecision,
        attachment_consent::{IndexedAttachmentConsent, PublicationPolicy, ReceiveClass},
        delivery_store::DeliveryLimits,
        file_consent::Decision,
        filebook::indexed::{FileOffer, IndexedFileBook},
        transcript_repository::{FILE_CONSENT, publication::PublishedHistorySource},
    },
    storage::{
        database::CommittedSource,
        profile::{
            context::ProfileStorage,
            manifest,
            participant::event_ownership::{self, ParticipantEventOwner},
        },
        record_log::EncryptedRecordLog,
    },
};
use bincode::Options;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const REMOTE_DECISION_SQL: &str = "SELECT decision,direct_override FROM file_consent_decisions
                 WHERE account=CAST(?1 AS TEXT) AND manifest=CAST(?2 AS BLOB)
                 AND NOT EXISTS (SELECT 1 FROM file_consent_received
                     WHERE account=CAST(?1 AS TEXT) AND manifest=CAST(?2 AS BLOB) LIMIT 1 OFFSET 1)";
const UNIQUE_RECIPIENT_SQL: &str = "SELECT recipient FROM file_consent_received
    WHERE account=CAST(?1 AS TEXT) AND manifest=CAST(?2 AS BLOB) ORDER BY recipient LIMIT 2";
const OFFER_SCAN_RUNTIME_LIMIT: usize = 512;
const OFFER_SCAN_CHECKPOINT_INTERVAL: Duration = Duration::from_secs(30);

struct OfferScanProgress {
    position: i64,
    durable: i64,
    checkpoint_at: Instant,
    touched: Instant,
}

// Decision::open admits <=1024 ciphertext bytes, an empty parent list and a
// canonical 64-byte signature. This includes every valid encoded Event header.
const CONTROL_BYTES: usize = 2048;
const SCHEMA: &str = "
CREATE TABLE file_consent_counts(account TEXT PRIMARY KEY REFERENCES participant_account_namespaces(account_id),published INTEGER NOT NULL CHECK(published>=0),received INTEGER NOT NULL CHECK(received>=0),decisions INTEGER NOT NULL CHECK(decisions>=0)) WITHOUT ROWID;
CREATE TABLE file_consent_published(account TEXT NOT NULL REFERENCES file_consent_counts(account),manifest BLOB NOT NULL CHECK(length(manifest)=32),sequence BLOB NOT NULL CHECK(length(sequence)=8),event BLOB NOT NULL CHECK(length(event)=32),body BLOB NOT NULL CHECK(length(body)<=2048),session BLOB CHECK(session IS NULL OR length(session)=16),generation BLOB CHECK(generation IS NULL OR length(generation)=8),PRIMARY KEY(account,manifest)) WITHOUT ROWID;
CREATE TABLE file_consent_received(account TEXT NOT NULL REFERENCES file_consent_counts(account),manifest BLOB NOT NULL CHECK(length(manifest)=32),recipient BLOB NOT NULL CHECK(length(recipient)=32),sequence BLOB NOT NULL CHECK(length(sequence)=8),event BLOB NOT NULL CHECK(length(event)=32),body BLOB NOT NULL CHECK(length(body)<=2048),PRIMARY KEY(account,manifest,recipient)) WITHOUT ROWID;
CREATE TABLE file_consent_decisions(account TEXT NOT NULL REFERENCES file_consent_counts(account),manifest BLOB NOT NULL CHECK(length(manifest)=32),decision INTEGER NOT NULL CHECK(decision BETWEEN 0 AND 2),direct_override INTEGER CHECK(direct_override BETWEEN 0 AND 2),PRIMARY KEY(account,manifest)) WITHOUT ROWID;
";

fn invalid(message: &str) -> LogError {
    LogError::CorruptFile(message.into())
}
fn decision_code(value: ReceiveDecision) -> i64 {
    match value {
        ReceiveDecision::Pending => 0,
        ReceiveDecision::Accepted => 1,
        ReceiveDecision::Declined => 2,
    }
}
fn decision_value(value: i64) -> Result<ReceiveDecision, LogError> {
    match value {
        0 => Ok(ReceiveDecision::Pending),
        1 => Ok(ReceiveDecision::Accepted),
        2 => Ok(ReceiveDecision::Declined),
        _ => Err(invalid("invalid file consent decision")),
    }
}
fn active_on(c: &Connection) -> Result<AccountPublic, LogError> {
    let bytes: Vec<u8> = c.query_row(
        "SELECT account FROM participant_profile WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    Ok(AccountPublic {
        ed25519_pub: bytes
            .try_into()
            .map_err(|_| invalid("invalid file consent owner"))?,
    })
}
fn initialize_on(c: &Connection, account: &str) -> Result<(), LogError> {
    c.execute(
        "INSERT OR IGNORE INTO file_consent_counts VALUES(?1,0,0,0)",
        [account],
    )?;
    Ok(())
}
fn reserve_on(c: &Connection, account: &str, kind: &str, limit: usize) -> Result<(), LogError> {
    let sql = match kind {
        "published" => {
            "UPDATE file_consent_counts SET published=published+1 WHERE account=?1 AND published<?2"
        }
        "received" => {
            "UPDATE file_consent_counts SET received=received+1 WHERE account=?1 AND received<?2"
        }
        "decisions" => {
            "UPDATE file_consent_counts SET decisions=decisions+1 WHERE account=?1 AND decisions<?2"
        }
        _ => return Err(invalid("invalid consent counter")),
    };
    if c.execute(
        sql,
        params![
            account,
            i64::try_from(limit).map_err(|_| invalid("invalid consent limit"))?
        ],
    )? != 1
    {
        return Err(LogError::Serialization("file consent control limit".into()));
    }
    Ok(())
}
fn decision_on(
    c: &Connection,
    account: &str,
    manifest: EventId,
) -> Result<Option<(i64, Option<i64>)>, LogError> {
    Ok(c.query_row("SELECT decision,direct_override FROM file_consent_decisions WHERE account=?1 AND manifest=?2",params![account,manifest.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
}
fn put_decision_on(
    c: &Connection,
    account: &str,
    id: EventId,
    decision: ReceiveDecision,
    direct: bool,
    limit: usize,
) -> Result<(), LogError> {
    if decision_on(c, account, id)?.is_none() {
        reserve_on(c, account, "decisions", limit)?;
    }
    let code = decision_code(decision);
    c.execute("INSERT INTO file_consent_decisions VALUES(?1,?2,?3,?4) ON CONFLICT(account,manifest) DO UPDATE SET decision=excluded.decision,direct_override=excluded.direct_override",params![account,id.as_bytes().as_slice(),code,direct.then_some(code)])?;
    Ok(())
}
fn body(event: &Event) -> Result<Vec<u8>, LogError> {
    let size =
        bincode::serialized_size(event).map_err(|e| LogError::Serialization(e.to_string()))?;
    if size > CONTROL_BYTES as u64 {
        return Err(invalid("file consent event exceeds its admitted format"));
    }
    bincode::serialize(event).map_err(|e| LogError::Serialization(e.to_string()))
}
/// Signature evidence for one immutable event. This grants no permission to
/// write or acknowledge the control, and never survives the synchronous call.
pub(in crate::node) struct SignedControl<'a> {
    event: &'a Event,
    decision: Decision,
}

impl<'a> SignedControl<'a> {
    pub(in crate::node) fn open(event: &'a Event) -> Option<Self> {
        Some(Self {
            event,
            decision: Decision::open(event)?,
        })
    }

    pub(in crate::node) fn decision(&self) -> &Decision {
        &self.decision
    }
}

fn apply_on(c: &Connection, account: &str, record: Record, limit: usize) -> Result<(), LogError> {
    initialize_on(c, account)?;
    let (event, published, direct) = match record {
        Record::Observed { manifest, decision } => {
            return put_decision_on(c, account, manifest, decision, true, limit);
        }
        Record::Published(event) => (event, true, false),
        Record::Received(event) => (event, false, false),
        Record::ReceivedDirect(event) => (event, false, true),
    };
    let control =
        SignedControl::open(&event).ok_or_else(|| invalid("invalid file consent control"))?;
    apply_signed_on(c, account, &control, published, direct, limit)
}

fn apply_signed_on(
    c: &Connection,
    account: &str,
    control: &SignedControl<'_>,
    published: bool,
    direct: bool,
    limit: usize,
) -> Result<(), LogError> {
    let event = control.event;
    let payload = control.decision();
    let sequence = event.seq.to_be_bytes();
    let old: Option<Vec<u8>> = if published {
        c.query_row(
            "SELECT sequence FROM file_consent_published WHERE account=?1 AND manifest=?2",
            params![account, payload.manifest.as_bytes().as_slice()],
            |r| r.get(0),
        )
        .optional()?
    } else {
        c.query_row("SELECT sequence FROM file_consent_received WHERE account=?1 AND manifest=?2 AND recipient=?3",params![account,payload.manifest.as_bytes().as_slice(),payload.recipient.ed25519_pub.as_slice()],|r|r.get(0)).optional()?
    };
    let changed = old.as_deref().is_none_or(|old| old < sequence.as_slice());
    if changed {
        if old.is_none() {
            reserve_on(
                c,
                account,
                if published { "published" } else { "received" },
                limit,
            )?;
        }
        let bytes = body(event)?;
        if published {
            c.execute("INSERT INTO file_consent_published VALUES(?1,?2,?3,?4,?5,NULL,NULL) ON CONFLICT(account,manifest) DO UPDATE SET sequence=excluded.sequence,event=excluded.event,body=excluded.body",params![account,payload.manifest.as_bytes().as_slice(),sequence.as_slice(),event.id.as_bytes().as_slice(),bytes])?;
        } else {
            c.execute("INSERT INTO file_consent_received VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(account,manifest,recipient) DO UPDATE SET sequence=excluded.sequence,event=excluded.event,body=excluded.body",params![account,payload.manifest.as_bytes().as_slice(),payload.recipient.ed25519_pub.as_slice(),sequence.as_slice(),event.id.as_bytes().as_slice(),bytes])?;
        }
    }
    if !published
        && (direct
            || (changed
                && decision_on(c, account, payload.manifest)?
                    .and_then(|(_, value)| value)
                    .is_none_or(|value| value == 1)))
    {
        put_decision_on(c, account, payload.manifest, payload.decision, false, limit)?;
    }
    Ok(())
}

// Distinct provenance for per-file explicit actions versus legacy policy generations.
// The deployed session column previously held UUIDv4 values or migration NULLs;
// this marker's version nibble is not 4, so neither can qualify accidentally.
// Older binaries miss the action marker and safely publish a fresh signed control.
#[cfg(test)]
const DURABLE_POLICY_MARKER: &[u8; 16] = b"MTConsentPolicy1";
const FILE_ACTION_MARKER: &[u8; 16] = b"MTConsentAction1";

// Intrinsic signature facts only; current SQL ownership, selection and policy
// remain authoritative. No Event bodies or authorization snapshots are retained.
const VERIFIED_CONTROL_LIMIT: usize = 1024;
#[derive(Default)]
struct VerifiedControls {
    decisions: HashMap<[u8; 32], Decision>,
    order: VecDeque<[u8; 32]>,
}
pub(in crate::node) struct PublishedControl {
    pub event: Event,
    pub decision: Decision,
    pub action_sequence: Option<u64>,
}

#[derive(Clone, Copy)]
struct RemoteDecisionRead {
    source: CommittedSource,
    manifest: EventId,
    decision: Option<ReceiveDecision>,
}

pub(crate) struct IndexedFileConsentStore {
    source: PublishedHistorySource,
    owner: Option<ParticipantEventOwner>,
    limit: usize,
    offer_scans: HashMap<[u8; 32], OfferScanProgress>,
    verified_controls: RefCell<VerifiedControls>,
    last_remote: std::cell::Cell<Option<RemoteDecisionRead>>,
    last_incomplete: std::cell::Cell<Option<(CommittedSource, EventId)>>,
    #[cfg(test)]
    fail_writes: bool,
    #[cfg(test)]
    publication_reads: std::cell::Cell<usize>,
    #[cfg(test)]
    pub(in crate::node) remote_decision_reads: std::cell::Cell<usize>,
    #[cfg(test)]
    pub(in crate::node) admission_batches: std::cell::Cell<usize>,
    #[cfg(test)]
    pub(in crate::node) decision_snapshot_reads: std::cell::Cell<usize>,
}
pub(in crate::node) struct ReceivedDecision {
    pub event: EventId,
    pub decision: Decision,
}

pub(in crate::node) type DecisionSnapshot = Result<Option<(EventId, Decision)>, LogError>;

impl IndexedFileConsentStore {
    fn decode_control(
        &self,
        body: &[u8],
        manifest: EventId,
        recipient: Option<&[u8; 32]>,
    ) -> Result<(Event, Decision), LogError> {
        if body.len() > CONTROL_BYTES {
            return Err(invalid("oversized indexed file consent"));
        }
        let event: Event = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(CONTROL_BYTES as u64)
            .reject_trailing_bytes()
            .deserialize(body)
            .map_err(|_| invalid("invalid indexed file consent"))?;
        // Bind every byte, including signature and claimed ID. A claimed ID by
        // itself cannot qualify another unverified representation of an event.
        let key: [u8; 32] = Sha256::digest(body).into();
        let cached = self.verified_controls.borrow().decisions.get(&key).cloned();
        let decision = match cached.as_ref() {
            Some(decision) => decision.clone(),
            None => Decision::open(&event)
                .ok_or_else(|| invalid("invalid signed indexed file consent"))?,
        };
        if decision.manifest != manifest
            || recipient.is_some_and(|key| key != &decision.recipient.ed25519_pub)
        {
            return Err(invalid("indexed file consent identity changed"));
        }
        if cached.is_none() {
            let mut verified = self.verified_controls.borrow_mut();
            if verified.decisions.len() == VERIFIED_CONTROL_LIMIT
                && let Some(oldest) = verified.order.pop_front()
            {
                verified.decisions.remove(&oldest);
            }
            verified.decisions.insert(key, decision.clone());
            verified.order.push_back(key);
        }
        Ok((event, decision))
    }
    fn durable_offer_scan_position_on(
        c: &Connection,
        owner: &ParticipantEventOwner,
        peer: &[u8; 32],
    ) -> Result<i64, LogError> {
        Ok(c.query_row(
            "SELECT after_ordinal FROM file_consent_offer_scan WHERE account=?1 AND peer=?2",
            params![owner.namespace(), peer.as_slice()],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
    }
    fn durable_offer_scan_position(&self, peer: &[u8; 32]) -> Result<i64, LogError> {
        self.source.check_barrier()?;
        self.source
            .profile()
            .database()
            .read(|c| Self::durable_offer_scan_position_on(c, self.check_on(c)?, peer))
    }

    fn effective_offer_position(&self, peer: &[u8; 32], durable: i64) -> i64 {
        // Another live handle may have checkpointed this peer. Its durable
        // position supersedes our hint; a fresh retry must still make progress.
        self.offer_scans
            .get(peer)
            .filter(|scan| scan.durable == durable)
            .map_or(durable, |scan| scan.position)
    }

    #[cfg(test)]
    pub(crate) fn offer_scan_position(&self, peer: &[u8; 32]) -> Result<i64, LogError> {
        Ok(self.effective_offer_position(peer, self.durable_offer_scan_position(peer)?))
    }

    pub(in crate::node) fn begin_offer_scan(
        &self,
        peer: &[u8; 32],
        files: &IndexedFileBook,
    ) -> Result<(i64, Option<Vec<FileOffer>>), LogError> {
        self.source.check_barrier()?;
        let profile = self.source.profile();
        profile.database().read(|c| {
            let owner = self.check_on(c)?;
            let durable = Self::durable_offer_scan_position_on(c, owner, peer)?;
            let position = self.effective_offer_position(peer, durable);
            let author = crate::eventlog::Author::from_ed25519(*peer);
            let page = files.consent_page_on(c, profile, owner, author, position)?;
            Ok((position, page))
        })
    }

    pub(crate) fn advance_offer_scan(
        &mut self,
        peer: &[u8; 32],
        before: i64,
        after: i64,
    ) -> Result<(), LogError> {
        let durable = self.durable_offer_scan_position(peer)?;
        let previous = self
            .offer_scans
            .get(peer)
            .filter(|scan| scan.durable == durable);
        if previous.map_or(durable, |scan| scan.position) != before || after < 0 {
            return Err(LogError::StaleCursor);
        }
        if before == after {
            return Ok(());
        }
        let now = Instant::now();
        let checkpoint = after > durable
            && previous.is_none_or(|scan| {
                now.duration_since(scan.checkpoint_at) >= OFFER_SCAN_CHECKPOINT_INTERVAL
            });
        let checkpoint_at = previous.map_or(now, |scan| scan.checkpoint_at);
        if checkpoint {
            // Discovery is a replayable hint, never durable consent acceptance.
            // Checkpoint new high-water progress so short restarts still advance.
            // Wrapping through old offers is volatile fairness, not new input;
            // neither elapsed time nor a changed rotation position makes it durable.
            #[cfg(test)]
            self.check_write_failure()?;
            self.source.profile().database().offer_scan_transaction(|c| {
                let owner = self.check_on(c)?;
                c.execute("INSERT OR IGNORE INTO file_consent_offer_scan VALUES(?1,?2,0)", params![owner.namespace(), peer.as_slice()])?;
                if c.execute("UPDATE file_consent_offer_scan SET after_ordinal=?3 WHERE account=?1 AND peer=?2 AND after_ordinal=?4", params![owner.namespace(), peer.as_slice(), after, durable])? != 1 {
                    return Err(LogError::StaleCursor);
                }
                Ok(())
            })?;
        }
        // Failed required writes never publish the runtime cursor or reset the
        // checkpoint clock. Eviction may replay old discovery after re-admission,
        // while preserving its already durable restart position.
        if !self.offer_scans.contains_key(peer)
            && self.offer_scans.len() >= OFFER_SCAN_RUNTIME_LIMIT
        {
            let oldest = *self
                .offer_scans
                .iter()
                .min_by_key(|(_, scan)| scan.touched)
                .expect("full offer scan cache")
                .0;
            self.offer_scans.remove(&oldest);
        }
        self.offer_scans.insert(
            *peer,
            OfferScanProgress {
                position: after,
                durable: if checkpoint { after } else { durable },
                checkpoint_at: if checkpoint { now } else { checkpoint_at },
                touched: now,
            },
        );
        Ok(())
    }

    pub(crate) fn authenticate_legacy(
        profile: &ProfileStorage,
        path: &Path,
        password: &str,
    ) -> Result<(), LogError> {
        PublishedHistorySource::authenticate_legacy::<Record>(
            profile,
            path,
            password,
            FILE_CONSENT,
            MAGIC,
        )
    }
    pub(crate) fn from_profile(
        profile: Arc<ProfileStorage>,
        path: &Path,
        password: &str,
    ) -> Result<Self, LogError> {
        let limits = DeliveryLimits::default();
        let limit = limits
            .completed_receipts
            .saturating_mul(limits.destinations);
        profile.database().transaction(|c| {
            let present: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='file_consent_counts')",
                [],
                |r| r.get(0),
            )?;
            let registry: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='auxiliary_history_sources')",
                [],
                |r| r.get(0),
            )?;
            let published = registry
                && c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM auxiliary_history_sources WHERE kind=?1)",
                    [FILE_CONSENT],
                    |r| r.get::<_, bool>(0),
                )?;
            if !present && !published {
                c.execute_batch(SCHEMA)?;
            }
            manifest::validate_ddl(c, SCHEMA)?;
            const SCAN_SCHEMA: &str="CREATE TABLE file_consent_offer_scan(account TEXT NOT NULL REFERENCES file_consent_counts(account),peer BLOB NOT NULL CHECK(length(peer)=32),after_ordinal INTEGER NOT NULL CHECK(typeof(after_ordinal)='integer' AND after_ordinal>=0),PRIMARY KEY(account,peer)) WITHOUT ROWID;";
            let scan:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='file_consent_offer_scan')",[],|r|r.get(0))?;
            if !scan { c.execute_batch(SCAN_SCHEMA)?; }
            manifest::validate_ddl(c,SCAN_SCHEMA)
        })?;
        let source = PublishedHistorySource::open(
            profile,
            path,
            password,
            FILE_CONSENT,
            |c, path, password| {
                let mut namespace = None;
                let log = EncryptedRecordLog::<Record>::open_with_visitor(
                    path,
                    password,
                    MAGIC,
                    |record| {
                        if namespace.is_none() {
                            namespace = Some(event_ownership::legacy_source_namespace_on(
                                c,
                                "file consent",
                            )?);
                        }
                        apply_on(
                            c,
                            namespace.as_deref().expect("resolved source namespace"),
                            record,
                            limit,
                        )
                    },
                )?;
                log.sync()
            },
        )?;
        let mut store = Self {
            source,
            owner: None,
            limit,
            offer_scans: HashMap::new(),
            verified_controls: RefCell::default(),
            last_remote: Default::default(),
            last_incomplete: Default::default(),
            #[cfg(test)]
            fail_writes: false,
            #[cfg(test)]
            publication_reads: Default::default(),
            #[cfg(test)]
            remote_decision_reads: Default::default(),
            #[cfg(test)]
            admission_batches: Default::default(),
            #[cfg(test)]
            decision_snapshot_reads: Default::default(),
        };
        store.capture(true)?;
        Ok(store)
    }
    fn capture(&mut self, migration: bool) -> Result<(), LogError> {
        self.last_remote.set(None);
        self.last_incomplete.set(None);
        self.owner = self.source.profile().database().transaction(|c| {
            let account = active_on(c)?;
            initialize_on(c, &account.account_id())?;
            match event_ownership::capture_event_owner_on(c, &account) {
                Ok(owner) => Ok(Some(owner)),
                Err(LogError::StaleCursor) if migration => Ok(None),
                Err(error) => Err(error),
            }
        })?;
        Ok(())
    }
    pub(crate) fn recapture(&mut self) -> Result<(), LogError> {
        self.capture(false)?;
        self.offer_scans.clear();
        *self.verified_controls.get_mut() = VerifiedControls::default();
        Ok(())
    }
    fn check_on<'a>(&'a self, c: &Connection) -> Result<&'a ParticipantEventOwner, LogError> {
        let owner = self.owner.as_ref().ok_or(LogError::StaleCursor)?;
        event_ownership::check_event_owner_on(c, owner)?;
        Ok(owner)
    }
    #[cfg(test)]
    fn check_write_failure(&self) -> Result<(), LogError> {
        if self.fail_writes {
            return Err(LogError::Io(std::io::Error::other(
                "injected consent write failure",
            )));
        }
        Ok(())
    }
    fn check_write(&self) -> Result<(), LogError> {
        #[cfg(test)]
        self.check_write_failure()?;
        self.source.check_write()
    }
    #[cfg(test)]
    pub(crate) fn published_control(&self, id: EventId) -> Result<Option<Event>, LogError> {
        Ok(self
            .published_control_with_decision(id)?
            .map(|(event, _)| event))
    }
    #[cfg(test)]
    pub(crate) fn published_control_with_decision(
        &self,
        id: EventId,
    ) -> Result<Option<(Event, Decision)>, LogError> {
        Ok(self
            .published_control_snapshot(id)?
            .map(|row| (row.event, row.decision)))
    }

    /// Caller holds delivery, attachment policy and consent in that order.
    /// Check the filesystem barrier before entering the shared SQL guard.
    pub(in crate::node) fn publication_inputs(
        &self,
        policy: &IndexedAttachmentConsent,
        file: crate::eventlog::ConversationId,
        class: ReceiveClass,
        contact: &str,
        manifest: EventId,
    ) -> Result<(PublicationPolicy, Option<PublishedControl>), LogError> {
        self.source.check_barrier()?;
        policy.with_publication_policy(file, class, contact, |c, profile, owner| {
            // The policy already verified this exact account and adoption
            // generation. An equal account alone cannot qualify a different DB.
            if !std::ptr::eq(profile.database(), self.source.profile().database())
                || self.owner.as_ref() != Some(owner)
            {
                return Err(LogError::StaleCursor);
            }
            self.published_control_on(c, owner, manifest)
        })
    }

    #[cfg(test)]
    pub(in crate::node) fn published_control_snapshot(
        &self,
        id: EventId,
    ) -> Result<Option<PublishedControl>, LogError> {
        self.source.check_barrier()?;
        self.source
            .profile()
            .database()
            .read(|c| self.published_control_on(c, self.check_on(c)?, id))
    }

    /// Match the signed decision and its action provenance from one selected row.
    fn published_control_on(
        &self,
        c: &Connection,
        owner: &ParticipantEventOwner,
        id: EventId,
    ) -> Result<Option<PublishedControl>, LogError> {
        #[cfg(test)]
        self.publication_reads.set(self.publication_reads.get() + 1);
        let mut statement = c.prepare_cached(
            "SELECT CASE WHEN length(body)<=?3 THEN body END, session IS ?4,
                        CASE WHEN length(generation)=8 THEN generation END
                 FROM file_consent_published WHERE account=?1 AND manifest=?2",
        )?;
        let mut rows = statement.query(params![
            owner.namespace(),
            id.as_bytes().as_slice(),
            CONTROL_BYTES as i64,
            FILE_ACTION_MARKER.as_slice(),
        ])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let body = row
            .get_ref(0)?
            .as_blob()
            .map_err(|_| invalid("invalid published consent body"))?;
        let (event, decision) = self.decode_control(body, id, None)?;
        // A legacy generation cannot attest an action. A current marker
        // with missing or invalid bytes must fail even for action zero.
        let action_sequence = if row.get::<_, bool>(1)? {
            let bytes = row
                .get_ref(2)?
                .as_blob()
                .map_err(|_| invalid("missing consent action sequence"))?;
            Some(u64::from_be_bytes(
                bytes
                    .try_into()
                    .map_err(|_| invalid("invalid consent action sequence"))?,
            ))
        } else {
            None
        };
        Ok(Some(PublishedControl {
            event,
            decision,
            action_sequence,
        }))
    }
    #[cfg(test)]
    pub(crate) fn published_generation(&self, id: EventId) -> Result<Option<u64>, LogError> {
        self.source.profile().database().read(|c|{
            let owner=self.check_on(c)?;
            let bytes:Option<Vec<u8>>=c.query_row("SELECT generation FROM file_consent_published WHERE account=?1 AND manifest=?2 AND session=?3",params![owner.namespace(),id.as_bytes().as_slice(),DURABLE_POLICY_MARKER.as_slice()],|r|r.get(0)).optional()?;
            bytes.map(|bytes|bytes.try_into().map(u64::from_be_bytes).map_err(|_|invalid("invalid consent generation"))).transpose()
        })
    }
    /// Action provenance qualifies reuse; the current policy generation separately
    /// fences publication inside the transaction while the Node policy guard is held.
    pub(crate) fn publish_control_for_action(
        &mut self,
        event: Event,
        policy_generation: u64,
        action_sequence: u64,
    ) -> Result<(), LogError> {
        let control =
            SignedControl::open(&event).ok_or_else(|| invalid("invalid file consent control"))?;
        self.check_write()?;
        self.source.profile().database().transaction(|c| {
            let owner = self.check_on(c)?;
            let account = owner.namespace();
            let current: i64 = c.query_row("SELECT generation FROM attachment_policy_state WHERE account=?1", [&account], |r| r.get(0))?;
            let current = u64::try_from(current).map_err(|_| invalid("invalid attachment policy generation"))?;
            if current != policy_generation {
                return Err(invalid("attachment policy changed before consent publication"));
            }
            initialize_on(c, &account)?;
            apply_signed_on(c, &account, &control, true, false, self.limit)?;
            c.execute("UPDATE file_consent_published SET session=?3,generation=?4 WHERE account=?1 AND manifest=?2", params![account, control.decision().manifest.as_bytes().as_slice(), FILE_ACTION_MARKER.as_slice(), action_sequence.to_be_bytes().as_slice()])?;
            Ok(())
        })
    }
    /// `generation` must come from the current owner-checked durable
    /// IndexedAttachmentConsent policy while its guard remains held. The Node
    /// caller also requires exact Decision equality before reusing publication;
    /// this marker must never qualify a legacy launch-local generation.
    #[cfg(test)]
    pub(crate) fn publish_control(
        &mut self,
        event: Event,
        generation: u64,
    ) -> Result<(), LogError> {
        let payload =
            Decision::open(&event).ok_or_else(|| invalid("invalid file consent control"))?;
        self.check_write()?;
        self.source.profile().database().transaction(|c|{
            let owner=self.check_on(c)?;let account=owner.namespace();
            apply_on(c,&account,Record::Published(event),self.limit)?;
            c.execute("UPDATE file_consent_published SET session=?3,generation=?4 WHERE account=?1 AND manifest=?2",params![account,payload.manifest.as_bytes().as_slice(),DURABLE_POLICY_MARKER.as_slice(),generation.to_be_bytes().as_slice()])?;Ok(())
        })
    }
    fn unique_recipient_on(
        c: &Connection,
        account: &str,
        id: EventId,
    ) -> Result<Option<[u8; 32]>, LogError> {
        let mut statement = c.prepare_cached(UNIQUE_RECIPIENT_SQL)?;
        let mut rows = statement.query(params![account, id.as_bytes().as_slice()])?;
        let first = rows
            .next()?
            .map(|row| row.get::<_, Vec<u8>>(0))
            .transpose()?;
        if rows.next()?.is_some() {
            return Ok(None);
        }
        first
            .map(|bytes| {
                bytes
                    .try_into()
                    .map_err(|_| invalid("invalid consent recipient"))
            })
            .transpose()
    }
    #[track_caller]
    pub(crate) fn remote_decision(&self, id: EventId) -> Result<Option<ReceiveDecision>, LogError> {
        let database = self.source.profile().database();
        // Never retain a decision through a failed read or owner transition.
        let prior = self.last_remote.take();
        database.read(|c| {
            #[cfg(test)]
            self.remote_decision_reads
                .set(self.remote_decision_reads.get() + 1);
            let owner = self.check_on(c)?;
            let source = database.committed_source_on(c)?;
            // The active transfer rechecks consent around each network exchange.
            // Only the durable row can be shared. The caller still resolves
            // any volatile fallback, live destination and route on every check.
            if let Some(read) = prior
                && read.manifest == id
                && source == Some(read.source)
            {
                self.last_remote.set(Some(read));
                return Ok(read.decision);
            }
            let row: Option<(i64, Option<i64>)> = c
                .prepare_cached(REMOTE_DECISION_SQL)?
                .query_row(
                    params![owner.namespace(), id.as_bytes().as_slice()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let decision = row.map(|(value, _)| decision_value(value)).transpose()?;
            self.last_remote
                .set(source.map(|source| RemoteDecisionRead {
                    source,
                    manifest: id,
                    decision,
                }));
            Ok(decision)
        })
    }
    fn received_body_on(
        &self,
        c: &Connection,
        account: &str,
        id: EventId,
        recipient: &[u8; 32],
    ) -> Result<Option<Vec<u8>>, LogError> {
        let bytes: Option<Vec<u8>> = c
            .prepare_cached(
                "SELECT CASE WHEN length(body)<=2048 THEN body ELSE NULL END
             FROM file_consent_received WHERE account=?1 AND manifest=?2 AND recipient=?3",
            )?
            .query_row(
                params![account, id.as_bytes().as_slice(), recipient.as_slice()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(bytes)
    }
    fn received_decoded_on(
        &self,
        c: &Connection,
        account: &str,
        id: EventId,
        recipient: &[u8; 32],
    ) -> Result<Option<(Event, Decision)>, LogError> {
        let bytes = self.received_body_on(c, account, id, recipient)?;
        bytes
            .map(|bytes| self.decode_control(&bytes, id, Some(recipient)))
            .transpose()
    }
    #[cfg(test)]
    fn received_on(
        &self,
        c: &Connection,
        account: &str,
        id: EventId,
        recipient: &[u8; 32],
    ) -> Result<Option<Event>, LogError> {
        Ok(self
            .received_decoded_on(c, account, id, recipient)?
            .map(|(event, _)| event))
    }
    /// Reuse intrinsic verification from this exact selected row. This is not
    /// a cached policy grant: every call still checks publication and ownership.
    #[cfg(test)]
    pub(crate) fn received_decision_for(
        &self,
        id: EventId,
        recipient: &PublicIdentity,
    ) -> Result<Option<Decision>, LogError> {
        Ok(self
            .received_decision_snapshot_for(id, recipient)?
            .map(|(_, decision)| decision))
    }
    #[track_caller]
    pub(crate) fn received_decision_snapshot_for(
        &self,
        id: EventId,
        recipient: &PublicIdentity,
    ) -> Result<Option<(EventId, Decision)>, LogError> {
        #[cfg(test)]
        self.decision_snapshot_reads
            .set(self.decision_snapshot_reads.get() + 1);
        self.source.check_barrier()?;
        let body = self.source.profile().database().read(|c| {
            self.received_body_on(
                c,
                &self.check_on(c)?.namespace(),
                id,
                &recipient.ed25519_pub,
            )
        })?;
        self.decode_snapshot(body, id, recipient)
    }

    fn decode_snapshot(
        &self,
        body: Option<Vec<u8>>,
        id: EventId,
        recipient: &PublicIdentity,
    ) -> DecisionSnapshot {
        let Some(body) = body else { return Ok(None) };
        let (event, decision) = self.decode_control(&body, id, Some(&recipient.ed25519_pub))?;
        if decision.recipient != *recipient {
            return Err(invalid("indexed file consent recipient binding changed"));
        }
        Ok(Some((event.id, decision)))
    }

    pub(in crate::node) const ADMISSION_BATCH: usize = 16;

    #[track_caller]
    pub(in crate::node) fn admission_snapshots(
        &self,
        id: EventId,
        recipients: &[PublicIdentity],
    ) -> Result<Vec<DecisionSnapshot>, LogError> {
        self.admission_page(&[id], recipients)
    }

    /// Read at most 32 KiB of signed bodies in manifest order, then recipient
    /// order. Keep errors at their original positions so a bad later row cannot
    /// starve an earlier job. Verify only after releasing the database guard.
    #[track_caller]
    pub(in crate::node) fn admission_page(
        &self,
        manifests: &[EventId],
        recipients: &[PublicIdentity],
    ) -> Result<Vec<DecisionSnapshot>, LogError> {
        let count = manifests.len().saturating_mul(recipients.len());
        if count > Self::ADMISSION_BATCH {
            return Err(invalid("oversized file consent admission batch"));
        }
        if count == 0 {
            return Ok(Vec::new());
        }
        #[cfg(test)]
        {
            self.admission_batches.set(self.admission_batches.get() + 1);
            self.decision_snapshot_reads
                .set(self.decision_snapshot_reads.get() + count);
        }
        self.source.check_barrier()?;
        let bodies = self.source.profile().database().read(|c| {
            let account = self.check_on(c)?.namespace();
            let mut bodies = Vec::with_capacity(count);
            for &id in manifests {
                for peer in recipients {
                    let body = self.received_body_on(c, &account, id, &peer.ed25519_pub);
                    bodies.push((id, peer, body));
                }
            }
            Ok(bodies)
        })?;
        Ok(bodies
            .into_iter()
            .map(|(id, peer, body)| self.decode_snapshot(body?, id, peer))
            .collect())
    }

    pub(in crate::node) fn received_decisions_page(
        &self,
        manifest: EventId,
        after: Option<[u8; 32]>,
    ) -> Result<(Vec<ReceivedDecision>, Option<[u8; 32]>), LogError> {
        const PAGE_SIZE: usize = 16;
        self.source.check_barrier()?;
        self.source.profile().database().read(|c| {
            let account = self.check_on(c)?.namespace();
            let mut statement = c.prepare_cached(
                "SELECT recipient, CASE WHEN length(body)<=2048 THEN body END
                 FROM file_consent_received WHERE account=?1 AND manifest=?2 AND recipient>?3
                 ORDER BY recipient LIMIT ?4",
            )?;
            let mut rows = statement.query(params![
                account,
                manifest.as_bytes().as_slice(),
                after.as_ref().map_or(&[][..], |key| key.as_slice()),
                (PAGE_SIZE + 1) as i64,
            ])?;
            let mut decisions = Vec::with_capacity(PAGE_SIZE);
            let mut last_recipient = [0; 32];
            while let Some(row) = rows.next()? {
                if decisions.len() == PAGE_SIZE {
                    return Ok((decisions, Some(last_recipient)));
                }
                let recipient: [u8; 32] = row
                    .get_ref(0)?
                    .as_blob()
                    .map_err(|_| invalid("invalid file consent recipient"))?
                    .try_into()
                    .map_err(|_| invalid("invalid file consent recipient length"))?;
                let body: Vec<u8> = row.get(1)?;
                let (event, decision) = self.decode_control(&body, manifest, Some(&recipient))?;
                last_recipient = recipient;
                decisions.push(ReceivedDecision {
                    event: event.id,
                    decision,
                });
            }
            Ok((decisions, None))
        })
    }
    fn unique_received_on(
        &self,
        c: &Connection,
        account: &str,
        id: EventId,
    ) -> Result<Option<(Event, Decision)>, LogError> {
        match Self::unique_recipient_on(c, account, id)? {
            Some(recipient) => self.received_decoded_on(c, account, id, &recipient),
            None => Ok(None),
        }
    }

    // File delivery takes many steps while waiting for the same recipient.
    // Reuse only absence of a unique completion, never a positive receipt.
    pub(in crate::node) fn received_completion(
        &self,
        id: EventId,
    ) -> Result<Option<Decision>, LogError> {
        let previous = self.last_incomplete.take();
        self.source.check_barrier()?;
        let database = self.source.profile().database();
        database.read(|c| {
            let owner = self.check_on(c)?;
            let key = database.committed_source_on(c)?.map(|source| (source, id));
            if key.is_some() && previous == key {
                self.last_incomplete.set(key);
                return Ok(None);
            }
            let completed = self
                .unique_received_on(c, &owner.namespace(), id)?
                .map(|(_, decision)| decision)
                .filter(|decision| decision.completion.is_some());
            if completed.is_none() {
                self.last_incomplete.set(key);
            }
            Ok(completed)
        })
    }
    #[cfg(test)]
    pub(crate) fn received_control(&self, id: EventId) -> Result<Option<Event>, LogError> {
        self.source.check_barrier()?;
        self.source.profile().database().read(|c| {
            let account = self.check_on(c)?.namespace();
            Ok(self
                .unique_received_on(c, &account, id)?
                .map(|(event, _)| event))
        })
    }
    #[cfg(test)]
    pub(crate) fn received_control_for(
        &self,
        id: EventId,
        recipient: &PublicIdentity,
    ) -> Result<Option<Event>, LogError> {
        self.source.check_barrier()?;
        self.source.profile().database().read(|c| {
            self.received_on(
                c,
                &self.check_on(c)?.namespace(),
                id,
                &recipient.ed25519_pub,
            )
        })
    }
    #[cfg(test)]
    pub(crate) fn receive_control(&mut self, event: Event) -> Result<bool, LogError> {
        self.receive(&event, false)
    }
    #[cfg(test)]
    pub(crate) fn receive_direct_control(&mut self, event: Event) -> Result<bool, LogError> {
        self.receive(&event, true)
    }
    #[cfg(test)]
    fn receive(&mut self, event: &Event, direct: bool) -> Result<bool, LogError> {
        let control =
            SignedControl::open(event).ok_or_else(|| invalid("invalid file consent control"))?;
        if !direct && !self.relay_control_needed(&control)? {
            return Ok(false);
        }
        self.commit_received_control(&control, direct)
    }

    /// Only a negative result is conclusive. Release both the database and
    /// consent guards before checking the group offer or a delivery card.
    pub(in crate::node) fn relay_control_needed(
        &self,
        control: &SignedControl<'_>,
    ) -> Result<bool, LogError> {
        self.source
            .profile()
            .database()
            .read(|c| self.receive_changes_on(c, control, false))
    }
    fn receive_changes_on(
        &self,
        c: &Connection,
        control: &SignedControl<'_>,
        direct: bool,
    ) -> Result<bool, LogError> {
        let event = control.event;
        let payload = control.decision();
        let account = self.check_on(c)?.namespace();
        let old: Option<(Vec<u8>, Vec<u8>)> = c
            .prepare_cached(
                "SELECT sequence,event FROM file_consent_received
                 WHERE account=?1 AND manifest=?2 AND recipient=?3",
            )?
            .query_row(
                params![
                    account,
                    payload.manifest.as_bytes().as_slice(),
                    payload.recipient.ed25519_pub.as_slice(),
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((sequence, id)) = old {
            if sequence.as_slice() > event.seq.to_be_bytes().as_slice()
                || (!direct && sequence.as_slice() == event.seq.to_be_bytes().as_slice())
            {
                return Ok(false);
            }
            if direct
                && id.as_slice() == event.id.as_bytes().as_slice()
                && decision_on(c, &account, payload.manifest)?
                    .is_none_or(|(_, value)| value.is_none())
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(in crate::node) fn commit_received_control(
        &mut self,
        control: &SignedControl<'_>,
        direct: bool,
    ) -> Result<bool, LogError> {
        // A direct answer can supersede an observation at the same sequence.
        // Keep its original check after eligibility, under the consent lock.
        if direct
            && !self
                .source
                .profile()
                .database()
                .read(|c| self.receive_changes_on(c, control, true))?
        {
            return Ok(false);
        }
        self.check_write()?;
        self.source.profile().database().transaction(|c| {
            if !self.receive_changes_on(c, control, direct)? {
                return Ok(false);
            }
            let account = self.check_on(c)?.namespace();
            initialize_on(c, &account)?;
            apply_signed_on(c, &account, control, false, direct, self.limit)?;
            Ok(true)
        })
    }
    pub(crate) fn observe_remote_decision(
        &mut self,
        id: EventId,
        decision: ReceiveDecision,
    ) -> Result<(), LogError> {
        let unchanged = self.source.profile().database().read(|c| {
            let account = self.check_on(c)?.namespace();
            Ok(decision_on(c, &account, id)?
                .is_some_and(|(value, _)| value == decision_code(decision)))
        })?;
        if unchanged {
            return Ok(());
        }
        self.check_write()?;
        self.source.profile().database().transaction(|c| {
            let account = self.check_on(c)?.namespace();
            if decision_on(c, &account, id)?
                .is_some_and(|(value, _)| value == decision_code(decision))
            {
                return Ok(());
            }
            apply_on(
                c,
                &account,
                Record::Observed {
                    manifest: id,
                    decision,
                },
                self.limit,
            )
        })
    }
    #[cfg(test)]
    pub(crate) fn fail_appends_for_test(&mut self, enabled: bool) -> std::io::Result<()> {
        self.fail_writes = enabled;
        Ok(())
    }
}

#[cfg(test)]
impl IndexedFileConsentStore {
    pub(in crate::node) fn open(path: &Path, password: &str) -> Result<Self, LogError> {
        use crate::{
            identity::{account::Account, device::DeviceIdentity},
            storage::profile::ProfileStorageLease,
        };
        let root = path
            .parent()
            .ok_or_else(|| invalid("missing test consent directory"))?;
        let device = DeviceIdentity::from_secret_bytes([87; 32], [88; 32]);
        let account = Account::from_secret_bytes([89; 32]);
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(root)?,
            &device.public(),
            &account.public(),
            &root.join("consent-test-events.log"),
            &root.join("consent-test-sent.log"),
            password,
        )?;
        profile.complete_participant(password, None)?;
        drop(crate::eventlog::persist::PersistentEventLog::open_profile(
            profile.clone(),
            password,
        )?);
        Self::from_profile(profile, path, password)
    }
    pub(super) fn received_controls(&self) -> std::vec::IntoIter<Event> {
        self.source.profile().database().read(|c|{
            let account=self.check_on(c)?.namespace();
            let mut statement=c.prepare("SELECT manifest,recipient,body FROM file_consent_received WHERE account=?1 ORDER BY manifest,recipient")?;
            let mut rows=statement.query([account])?;
            let mut events=Vec::new();
            while let Some(row)=rows.next()? {
                let id:Vec<u8>=row.get(0)?;
                let key:Vec<u8>=row.get(1)?;
                let body:Vec<u8>=row.get(2)?;
                events.push(self.decode_control(&body,EventId::new(id.try_into().map_err(|_|invalid("invalid consent manifest"))?),Some(&key.try_into().map_err(|_|invalid("invalid consent recipient"))?))?.0);
            }
            Ok(events)
        }).unwrap().into_iter()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        eventlog::ConversationId,
        identity::{account::Account, device::DeviceIdentity},
        storage::profile::participant,
    };
    fn payload(recipient: &DeviceIdentity, number: u8) -> Decision {
        Decision {
            file: ConversationId::new([number; 32]),
            manifest: EventId::new([number; 32]),
            sender: DeviceIdentity::generate().public(),
            recipient: recipient.public(),
            sender_account: Some("a".repeat(32)),
            recipient_account: "b".repeat(32),
            decision: ReceiveDecision::Accepted,
            completion: None,
        }
    }
    fn consent_offer_fixture(
        count: u8,
    ) -> (tempfile::TempDir, Arc<crate::node::Node>, DeviceIdentity) {
        use crate::{discovery::Announce, eventlog::EventKind, file::FileManifest};
        let directory = tempfile::tempdir().unwrap();
        let sender = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&sender, &Account::generate(), "Sender", 4000);
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.set_attachment_global_auto(true).unwrap();
        let host = crate::node::conversation::dm_conversation_id(
            &sender.public(),
            &node.identity.public(),
        );
        for index in 1..=count {
            let manifest = FileManifest {
                name: "empty.txt".into(),
                size: 0,
                mime: "text/plain".into(),
                checksum: crate::file::file_checksum(&[]),
                file_key: [3; 32],
                file_conv: ConversationId::new([index; 32]),
                chunk_count: 1,
            };
            let original = Event::new(
                &sender,
                host,
                u64::from(index),
                vec![],
                u64::from(index),
                1,
                EventKind::FileManifest,
                crate::dm::seal(
                    &sender,
                    &node.identity.public().x25519_pub,
                    &manifest.encode(),
                )
                .unwrap(),
            );
            node.accept_manifest_event(
                &original,
                &proof,
                crate::node::received_log::ReceivedEntry {
                    event_id: original.id,
                    conversation: host,
                    from: sender.user_id(),
                    wall_clock: 1,
                    plaintext: manifest.encode(),
                },
            )
            .unwrap();
        }
        (directory, node, sender)
    }

    #[test]
    fn stationary_consent_discovery_shares_one_checked_cursor_guard() {
        use crate::{
            node::filebook::indexed::OFFER_PAGE_QUERIES,
            storage::database::observations::READ_GUARDS,
        };
        for count in [0, 1, 7] {
            let (_directory, node, sender) = consent_offer_fixture(count);
            let discover = || node.file_consent_offers(&sender.public()).unwrap();
            let expected = discover();
            assert_eq!(expected.len(), usize::from(count));
            // A first checkpoint can invalidate the original page.
            assert_eq!(discover(), expected);
            let database = node.storage.database();
            let commits = database.successful_write_commits();
            let selects = OFFER_PAGE_QUERIES.get();
            let guards = READ_GUARDS.get();
            for _ in 0..32 {
                assert_eq!(discover(), expected);
            }
            assert_eq!(READ_GUARDS.get() - guards, 32);
            assert_eq!(OFFER_PAGE_QUERIES.get(), selects);
            assert_eq!(database.successful_write_commits(), commits);
            if count > 0 {
                database
                    .transaction(|c| {
                        c.execute("DELETE FROM file_book_offers", [])?;
                        Ok(())
                    })
                    .unwrap();
                assert!(discover().is_empty());
            }
        }
    }

    #[test]
    fn consent_discovery_checks_full_wrap_and_declines_another_profile() {
        use crate::storage::database::observations::READ_GUARDS;
        let (_directory, node, sender) = consent_offer_fixture(8);
        let sender = sender.public();
        let page = node.file_consent_offers(&sender).unwrap();
        assert_eq!(page.len(), 8);
        let guards = READ_GUARDS.get();
        assert_eq!(node.file_consent_offers(&sender).unwrap(), page);
        assert_eq!(READ_GUARDS.get() - guards, 1);

        let (_other_directory, other, _) = consent_offer_fixture(0);
        let files = other.files.lock().unwrap().clone();
        let (_, shared_page) = node
            .file_consent
            .lock()
            .unwrap()
            .begin_offer_scan(&sender.ed25519_pub, &files)
            .unwrap();
        assert!(shared_page.is_none());
    }

    #[test]
    fn consent_discovery_never_treats_a_short_suffix_as_complete() {
        use crate::storage::database::observations::READ_GUARDS;
        let (_directory, node, sender) = consent_offer_fixture(10);
        let discover = || {
            let guards = READ_GUARDS.get();
            let offers = node.file_consent_offers(&sender.public()).unwrap();
            // Cold, suffix and wrap each read the page with the cursor,
            // then independently recheck the cursor before moving it.
            assert_eq!(READ_GUARDS.get() - guards, 2);
            offers
        };
        let first = discover();
        let tail = discover();
        assert_eq!((first.len(), tail.len()), (8, 2));
        assert!(tail.iter().all(|offer| !first.contains(offer)));
        assert_eq!(discover(), first);
        assert_eq!(discover(), tail);
    }

    #[test]
    fn node_consent_exact_repeat_approval_refreshes_only_its_file() {
        let (directory, node, sender) = consent_offer_fixture(2);
        let offers = node.file_consent_offers(&sender.public()).unwrap();
        node.decide_attachment(offers[0].0, true).unwrap();
        let before = node
            .file_consent_controls(&sender.public(), &offers, false)
            .unwrap();
        node.decide_attachment(offers[1].0, true).unwrap();
        node.set_attachment_global_auto(false).unwrap();
        let unrelated = node
            .file_consent_controls(&sender.public(), &offers, false)
            .unwrap();
        assert_eq!(unrelated[0], before[0]);
        node.decide_attachment(offers[0].0, true).unwrap();
        let after = node
            .file_consent_controls(&sender.public(), &offers, false)
            .unwrap();
        assert_eq!(after[0].seq, before[0].seq + 1);
        assert_ne!(after[0].id, before[0].id);
        assert!(Decision::open(&after[0]) == Decision::open(&before[0]));
        assert_eq!(after[1], unrelated[1]);
        assert_eq!(
            node.file_consent_controls(&sender.public(), &offers, false)
                .unwrap(),
            after
        );
        let proof = node
            .historical_author(&sender.public().ed25519_pub)
            .unwrap();
        let keys = node.identity.secret_bytes();
        let account_key = node.account.secret_bytes();
        drop(node);
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::from_secret_bytes(keys.0, keys.1),
            Account::from_secret_bytes(account_key),
            &proof,
        );
        assert_eq!(
            node.file_consent_controls(&sender.public(), &offers, false)
                .unwrap(),
            after
        );
    }

    #[test]
    fn scalar_offer_routing_reads_one_guard_and_propagates_storage_errors() {
        use crate::storage::database::observations::READ_GUARDS;

        let (_directory, node, sender) = consent_offer_fixture(8);
        let peer = sender.public();
        let offers = node.file_consent_offers(&peer).unwrap();
        assert_eq!(offers.len(), 8);
        let before = READ_GUARDS.get();
        for &(file, manifest) in &offers {
            assert!(
                node.group_file_offer(file, manifest, &peer)
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(READ_GUARDS.get() - before, offers.len());

        let (file, manifest) = offers[0];
        node.log.lock().unwrap().fail_read_for(Some(manifest));
        assert!(matches!(
            node.group_file_offer(file, manifest, &peer),
            Err(crate::eventlog::LogError::Io(_))
        ));
        node.log.lock().unwrap().fail_read_for(None);
        let scope = node
            .log
            .lock()
            .unwrap()
            .event_conversation(&manifest)
            .unwrap()
            .unwrap();
        node.log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .begin_retirement(&scope)
            .unwrap();
        assert!(matches!(
            node.group_file_offer(file, manifest, &peer),
            Err(crate::eventlog::LogError::ConversationRetiring)
        ));
    }

    #[test]
    fn direct_offer_metadata_uses_one_guard_and_rechecks_membership() {
        use crate::{eventlog::EventKind, storage::database::observations::READ_GUARDS};
        let (_directory, node, sender) = consent_offer_fixture(8);
        let (_foreign_directory, foreign, _) = consent_offer_fixture(1);
        let scope = crate::node::conversation::dm_conversation_id(
            &sender.public(),
            &node.identity.public(),
        );
        let manifest = node.file_consent_offers(&sender.public()).unwrap()[0].1;
        let route = |log: &crate::eventlog::PersistentEventLog| {
            node.channel_checkpoints.file_offer_scope(log, &manifest)
        };
        let mut log = node.log.lock().unwrap();
        let repo = log.repository().unwrap();
        assert!(matches!(
            foreign.channel_checkpoints.direct_offer_only(repo, scope),
            Err(crate::eventlog::LogError::StaleCursor)
        ));
        assert!(matches!(
            foreign
                .channel_checkpoints
                .file_offer_scope(&log, &manifest),
            Err(crate::eventlog::LogError::StaleCursor)
        ));
        assert!(!route(&log).unwrap().unwrap().possible_group);
        let before = READ_GUARDS.get();
        for _ in 0..8 {
            assert!(!repo.has_kind(&scope, EventKind::MembershipChange).unwrap());
            assert!(
                !node
                    .channel_checkpoints
                    .has_local_channel_checkpoint(scope)
                    .unwrap()
            );
        }
        assert_eq!(READ_GUARDS.get() - before, 16);
        let before = READ_GUARDS.get();
        for _ in 0..8 {
            assert!(
                node.channel_checkpoints
                    .direct_offer_only(repo, scope)
                    .unwrap()
            );
        }
        assert_eq!(READ_GUARDS.get() - before, 8);
        log.append(crate::eventlog::Event::new(
            &sender,
            scope,
            9,
            vec![],
            9,
            9,
            EventKind::MembershipChange,
            vec![1],
        ))
        .unwrap();
        assert!(route(&log).unwrap().unwrap().possible_group);
        let repo = log.repository().unwrap();
        assert!(
            !node
                .channel_checkpoints
                .direct_offer_only(repo, scope)
                .unwrap()
        );
        repo.begin_retirement(&scope).unwrap();
        assert!(matches!(
            node.channel_checkpoints.direct_offer_only(repo, scope),
            Err(crate::eventlog::LogError::ConversationRetiring)
        ));
    }

    #[test]
    fn consent_publication_reads_each_offer_once_and_rejects_missing_action() {
        use crate::node::file_consent::signature_observations;

        let (_directory, node, sender) = consent_offer_fixture(8);
        let offers = node.file_consent_offers(&sender.public()).unwrap();
        assert_eq!(offers.len(), 8);
        let prepare = || node.file_consent_controls(&sender.public(), &offers, false);
        let take_reads = || node.file_consent.lock().unwrap().publication_reads.take();
        take_reads();
        signature_observations::reset();
        let first = prepare().unwrap();
        assert_eq!(first.len(), offers.len());
        assert_eq!(
            signature_observations::count(),
            offers.len(),
            "verify each new immutable control once, outside the write transaction"
        );
        assert_eq!(take_reads(), offers.len());
        assert_eq!(prepare().unwrap(), first);
        assert_eq!(take_reads(), offers.len());

        // A current marker requires an actual action, even for sequence zero.
        node.storage
            .database()
            .transaction(|c| {
                assert_eq!(
                    c.execute("UPDATE file_consent_published SET generation=NULL", [])?,
                    8
                );
                Ok(())
            })
            .unwrap();
        assert!(prepare().is_err());
    }

    #[test]
    fn consent_publication_reads_current_policy_once_per_offer() {
        use crate::storage::database::observations::READ_GUARDS;
        let (_directory, node, sender) = consent_offer_fixture(8);
        let offers = node.file_consent_offers(&sender.public()).unwrap();
        assert_eq!(offers.len(), 8);
        let mut policy = node.attachment_consent.lock().unwrap();
        use crate::node::attachment_consent::ReceiveClass::{Attachment, Automatic, Video};
        use ReceiveDecision::{Accepted, Declined, Pending};
        let contact = "b".repeat(32);
        let before = READ_GUARDS.get();
        for &(file, _) in &offers {
            policy.generation().unwrap();
            assert_eq!(policy.file_decision(file).unwrap(), None);
        }
        assert_eq!(READ_GUARDS.get() - before, 2 * offers.len());

        // Count the complete decision, including any default or contact rule.
        let attachment = Attachment {
            group: None,
            size: 1,
        };
        let video = Video { group: None };
        for class in [attachment, video, Automatic] {
            let before = READ_GUARDS.get();
            for &(file, _) in &offers {
                let result = policy.publication_policy(file, class, &contact).unwrap();
                assert_eq!(result.decision, Accepted);
                assert_eq!(result.action_sequence, 0);
            }
            assert_eq!(READ_GUARDS.get() - before, offers.len());
        }
        let (file, event) = offers[0];
        let check = |policy: &crate::node::attachment_consent::IndexedAttachmentConsent,
                     class,
                     expected| {
            let generation = policy.generation().unwrap();
            let before = READ_GUARDS.get();
            let snapshot = policy.publication_policy(file, class, &contact).unwrap();
            assert_eq!(READ_GUARDS.get() - before, 1);
            assert_eq!(snapshot.generation, generation);
            assert_eq!(snapshot.decision, expected);
            snapshot.action_sequence
        };
        policy.set_contact_auto(&contact, Some(false)).unwrap();
        check(&policy, attachment, Pending);
        check(&policy, video, Pending);
        policy.set_global_auto(false).unwrap();
        policy.set_contact_auto(&contact, Some(true)).unwrap();
        check(&policy, attachment, Accepted);
        drop(policy);
        node.set_video_auto(false).unwrap();
        let mut policy = node.attachment_consent.lock().unwrap();
        check(&policy, video, Pending);
        for accept in [true, false] {
            policy.decide(event, accept).unwrap();
            let expected = if accept { Accepted } else { Declined };
            let sequence = u64::try_from(policy.decision(event).unwrap().unwrap().1).unwrap();
            assert_eq!(check(&policy, attachment, expected), sequence);
            assert_eq!(check(&policy, video, expected), sequence);
            assert_eq!(check(&policy, Automatic, Accepted), sequence);
        }
    }

    #[test]
    fn consent_publication_inputs_share_only_the_checked_owner_and_guard() {
        use crate::storage::database::observations::READ_GUARDS;
        let (_dir, node, sender) = consent_offer_fixture(8);
        let offers = node.file_consent_offers(&sender.public()).unwrap();
        assert_eq!(offers.len(), 8);
        let contact = "b".repeat(32);
        let class = ReceiveClass::Attachment {
            group: None,
            size: 1,
        };
        for published in [false, true] {
            if published {
                assert_eq!(
                    node.file_consent_controls(&sender.public(), &offers, false)
                        .unwrap()
                        .len(),
                    8
                );
            }
            let policy = node.attachment_consent.lock().unwrap();
            let store = node.file_consent.lock().unwrap();
            let before = READ_GUARDS.get();
            for &(file, manifest) in &offers {
                policy.publication_policy(file, class, &contact).unwrap();
                assert_eq!(
                    store
                        .published_control_snapshot(manifest)
                        .unwrap()
                        .is_some(),
                    published
                );
            }
            assert_eq!(READ_GUARDS.get() - before, 16);
            let before = READ_GUARDS.get();
            for &(file, manifest) in &offers {
                let (decision, prior) = store
                    .publication_inputs(&policy, file, class, &contact, manifest)
                    .unwrap();
                assert_eq!(decision.decision, ReceiveDecision::Accepted);
                assert_eq!(prior.is_some(), published);
                if let Some(prior) = prior {
                    assert_eq!(prior.decision.manifest, manifest);
                    assert_eq!(prior.action_sequence, Some(decision.action_sequence));
                }
            }
            assert_eq!(READ_GUARDS.get() - before, 8);
        }

        let (file, manifest) = offers[0];
        node.set_attachment_global_auto(false).unwrap();
        let (_other_dir, other, _) = consent_offer_fixture(1);
        let other_owner = other.file_consent.lock().unwrap().owner.clone();
        let other_policy = other.attachment_consent.lock().unwrap();
        let policy = node.attachment_consent.lock().unwrap();
        let mut store = node.file_consent.lock().unwrap();
        let (decision, prior) = store
            .publication_inputs(&policy, file, class, &contact, manifest)
            .unwrap();
        assert_eq!(decision.decision, ReceiveDecision::Pending);
        assert_eq!(prior.unwrap().decision.decision, ReceiveDecision::Accepted);

        let owner = store.owner.take();
        assert!(matches!(
            store.publication_inputs(&policy, file, class, &contact, manifest),
            Err(LogError::StaleCursor)
        ));
        store.owner = other_owner;
        assert!(matches!(
            store.publication_inputs(&policy, file, class, &contact, manifest),
            Err(LogError::StaleCursor)
        ));
        // Even a caller presenting the same owner on a different profile fails.
        assert!(matches!(
            store.publication_inputs(&other_policy, file, class, &contact, manifest),
            Err(LogError::StaleCursor)
        ));
        store.owner = owner;
    }

    #[test]
    fn consent_action_publication_rejects_stale_policy_atomically() {
        let (_directory, node, sender) = consent_offer_fixture(1);
        let offers = node.file_consent_offers(&sender.public()).unwrap();
        let before = node
            .file_consent_controls(&sender.public(), &offers, false)
            .unwrap();
        let generation = node
            .attachment_consent
            .lock()
            .unwrap()
            .generation()
            .unwrap();
        node.set_attachment_global_auto(false).unwrap();
        let payload = Decision::open(&before[0]).unwrap();
        let next = payload.event(&node.identity, before[0].seq + 1).unwrap();
        let mut store = node.file_consent.lock().unwrap();
        assert!(
            store
                .publish_control_for_action(next, generation, 0)
                .is_err()
        );
        assert_eq!(
            store.published_control(offers[0].1).unwrap(),
            Some(before[0].clone())
        );
        assert_eq!(
            store
                .published_control_snapshot(offers[0].1)
                .unwrap()
                .unwrap()
                .action_sequence,
            Some(0)
        );
    }

    #[test]
    fn node_consent_controls_reuse_durable_policy_after_reopen() {
        let (directory, node, sender) = consent_offer_fixture(8);
        let proof = node
            .historical_author(&sender.public().ed25519_pub)
            .unwrap();
        let keys = node.identity.secret_bytes();
        let account_key = node.account.secret_bytes();
        let offers = node.file_consent_offers(&sender.public()).unwrap();
        assert_eq!(offers.len(), 8);
        let expected = node
            .file_consent_controls(&sender.public(), &offers, false)
            .unwrap();
        assert_eq!(expected.len(), 8);
        let generation = node
            .attachment_consent
            .lock()
            .unwrap()
            .generation()
            .unwrap();
        drop(node);
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::from_secret_bytes(keys.0, keys.1),
            Account::from_secret_bytes(account_key),
            &proof,
        );
        assert_eq!(
            node.attachment_consent
                .lock()
                .unwrap()
                .generation()
                .unwrap(),
            generation
        );
        let database = node.storage.database();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        for _ in 0..2 {
            let actual = node
                .file_consent_controls(&sender.public(), &offers, false)
                .unwrap();
            assert_eq!(
                actual
                    .iter()
                    .map(|event| (event.id, event.seq))
                    .collect::<Vec<_>>(),
                expected
                    .iter()
                    .map(|event| (event.id, event.seq))
                    .collect::<Vec<_>>(),
                "unchanged durable policy must preserve eight signed IDs/sequences across Node reopen"
            );
            assert!(
                actual
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| Decision::open(a) == Decision::open(b)),
                "reused controls must preserve the exact Decision payload"
            );
        }
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap(),
            changes,
            "reusing published controls must not republish SQL facts"
        );
        assert_eq!(database.successful_write_commits(), commits);

        // Unobserved preference changes do not manufacture new receiver demand.
        node.set_attachment_global_auto(false).unwrap();
        node.set_attachment_global_auto(true).unwrap();
        assert_eq!(
            node.file_consent_controls(&sender.public(), &offers, false)
                .unwrap(),
            expected
        );
    }

    #[test]
    fn node_consent_legacy_generation_refreshes_once_then_reuses() {
        for legacy in [
            None,
            Some(*uuid::Uuid::new_v4().as_bytes()),
            Some(*DURABLE_POLICY_MARKER),
        ] {
            let (_directory, node, sender) = consent_offer_fixture(8);
            let offers = node.file_consent_offers(&sender.public()).unwrap();
            let before = node
                .file_consent_controls(&sender.public(), &offers, false)
                .unwrap();
            let database = node.storage.database();
            database
                .transaction(|c| {
                    // Model deployed runtime UUIDs and migrated rows. Neither
                    // attests that its generation was a durable policy version.
                    c.execute(
                        "UPDATE file_consent_published SET session=?1",
                        [legacy.as_ref().map(|v| v.as_slice())],
                    )?;
                    Ok(())
                })
                .unwrap();
            let refreshed = node
                .file_consent_controls(&sender.public(), &offers, false)
                .unwrap();
            assert_eq!(refreshed.len(), 8);
            for (old, new) in before.iter().zip(&refreshed) {
                assert!(Decision::open(old) == Decision::open(new));
                assert_eq!(new.seq, old.seq + 1);
                assert_ne!(new.id, old.id);
            }
            let markers = database
                .read(|c| {
                    let mut q = c.prepare("SELECT session FROM file_consent_published")?;
                    Ok(q.query_map([], |r| r.get::<_, Vec<u8>>(0))?
                        .collect::<Result<Vec<_>, _>>()?)
                })
                .unwrap();
            assert_eq!(markers.len(), 8);
            assert!(
                markers.iter().all(|v| v.as_slice() == b"MTConsentAction1"),
                "only newly published controls qualify for durable-policy reuse"
            );
            assert_ne!(
                b"MTConsentPolicy1"[6] >> 4,
                4,
                "the versioned marker must be structurally distinct from legacy UUIDv4"
            );
            let changes = database.read(|c| Ok(c.total_changes())).unwrap();
            let commits = database.successful_write_commits();
            for _ in 0..2 {
                assert_eq!(
                    node.file_consent_controls(&sender.public(), &offers, false)
                        .unwrap(),
                    refreshed
                );
            }
            assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), changes);
            assert_eq!(database.successful_write_commits(), commits);
        }
    }

    #[test]
    fn node_consent_failed_policy_publication_preserves_prior_evidence() {
        let (_directory, node, sender) = consent_offer_fixture(1);
        let offers = node.file_consent_offers(&sender.public()).unwrap();
        let before = node
            .file_consent_controls(&sender.public(), &offers, false)
            .unwrap();
        let manifest = Decision::open(&before[0]).unwrap().manifest;
        let database = node.storage.database();
        let prior_generation = node
            .file_consent
            .lock()
            .unwrap()
            .published_generation(manifest)
            .unwrap();
        node.set_attachment_global_auto(false).unwrap();
        database.transaction(|c| {
            // Fail the generation/marker update after apply_on changed the
            // published event, so rollback must restore the entire evidence.
            c.execute_batch("CREATE TEMP TRIGGER fail_policy_marker BEFORE UPDATE OF session,generation ON main.file_consent_published BEGIN SELECT RAISE(ABORT,'injected policy marker failure'); END")?;
            Ok(())
        }).unwrap();
        assert!(
            node.file_consent_controls(&sender.public(), &offers, false)
                .is_err()
        );
        assert_eq!(
            node.file_consent
                .lock()
                .unwrap()
                .published_control(manifest)
                .unwrap(),
            Some(before[0].clone())
        );
        assert_eq!(
            node.file_consent
                .lock()
                .unwrap()
                .published_generation(manifest)
                .unwrap(),
            prior_generation
        );
        database
            .read(|c| {
                c.execute_batch("DROP TRIGGER temp.fail_policy_marker")?;
                Ok(())
            })
            .unwrap();
        let after = node
            .file_consent_controls(&sender.public(), &offers, false)
            .unwrap();
        assert_eq!(
            after[0].seq,
            before[0].seq + 1,
            "recovery must not consume a failed publication's sequence"
        );
        assert_ne!(after[0].id, before[0].id);
    }

    #[test]
    fn quiet_file_consent_event_iteration_preserves_controls_without_writes() {
        for count in [1, 8] {
            let (directory, node, sender) = consent_offer_fixture(count);
            let before = node.storage.database().successful_write_commits();
            crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.set(0));
            let expected = node.file_consent_events(&sender.public()).unwrap();
            assert_eq!(expected.len(), usize::from(count));
            assert!(
                node.storage.database().successful_write_commits() > before,
                "new consent controls and discovery progress must remain durable writes"
            );
            assert_eq!(
                crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.get()),
                0,
                "new SQL controls do not republish an unchanged durable barrier"
            );
            assert!(
                node.file_consent_events(&sender.public()).unwrap() == expected,
                "warming the same offer cycle must preserve its signed controls"
            );
            let database = node.storage.database();
            let changes = database
                .read(|connection| Ok(connection.total_changes()))
                .unwrap();
            let commits = database.successful_write_commits();
            crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.set(0));
            crate::node::file_consent::signature_observations::reset();
            for _ in 0..3 {
                assert!(
                    node.file_consent_events(&sender.public()).unwrap() == expected,
                    "quiet polling must refresh the same signed consent controls"
                );
            }
            assert_eq!(
                crate::node::file_consent::signature_observations::count(),
                0,
                "unchanged quiet consent polling must reuse intrinsic verification while refreshing current authority"
            );
            assert_eq!(
                database
                    .read(|connection| Ok(connection.total_changes()))
                    .unwrap(),
                changes,
                "a completed single-page offer cycle must not update its unchanged cursor"
            );
            assert_eq!(database.successful_write_commits(), commits);
            assert_eq!(
                crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.get()),
                0,
                "quiet consent discovery must not synchronize the parent directory"
            );
            let valid = &expected[0];
            let manifest = Decision::open(valid).unwrap().manifest;
            let mut bad_signature = valid.clone();
            bad_signature.sig[0] ^= 1;
            let mut bad_body = valid.clone();
            *bad_body.ciphertext.last_mut().unwrap() ^= 1;
            let mut bad_header = valid.clone();
            bad_header.seq += 1;
            for malformed in [bad_signature, bad_body, bad_header] {
                assert_eq!(malformed.id, valid.id, "tampering preserves the claimed ID");
                database
                    .transaction(|connection| {
                        connection.execute(
                            "UPDATE file_consent_published SET body=?1 WHERE manifest=?2",
                            params![body(&malformed)?, manifest.as_bytes().as_slice()],
                        )?;
                        Ok(())
                    })
                    .unwrap();
                assert!(
                    node.file_consent
                        .lock()
                        .unwrap()
                        .published_control(manifest)
                        .is_err(),
                    "a warmed claimed ID must not authenticate changed signature, payload or headers"
                );
                database
                    .transaction(|connection| {
                        connection.execute(
                            "UPDATE file_consent_published SET body=?1 WHERE manifest=?2",
                            params![body(valid)?, manifest.as_bytes().as_slice()],
                        )?;
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(
                    node.file_consent
                        .lock()
                        .unwrap()
                        .published_control(manifest)
                        .unwrap(),
                    Some(valid.clone())
                );
            }
            let path = directory.path().join("file-consent-controls.log");
            let barrier = std::fs::read(&path).unwrap();
            std::fs::write(&path, vec![0; barrier.len()]).unwrap();
            assert!(
                node.file_consent_events(&sender.public()).is_err(),
                "a no-op cursor must still reject a replaced source barrier"
            );
            std::fs::write(path, barrier).unwrap();
        }
    }

    #[test]
    fn direct_consent_controls_validate_each_manifest_once_without_group_replay() {
        let (_directory, node, sender) = consent_offer_fixture(8);
        let offers = node.file_consent_offers(&sender.public()).unwrap();
        assert_eq!(offers.len(), 8);
        let scope = crate::node::conversation::dm_conversation_id(
            &node.identity.public(),
            &sender.public(),
        );
        assert!(
            !node
                .channel_checkpoints
                .has_local_channel_checkpoint(scope)
                .unwrap()
        );
        {
            let log = node.log.lock().unwrap();
            for (_, manifest) in &offers {
                assert_eq!(log.event_conversation(manifest).unwrap(), Some(scope));
            }
            assert!(
                !log.repository()
                    .unwrap()
                    .has_kind(&scope, crate::eventlog::EventKind::MembershipChange)
                    .unwrap()
            );
        }
        let expected = node
            .file_consent_controls(&sender.public(), &offers, false)
            .unwrap();
        assert_eq!(expected.len(), 8);
        let database = node.storage.database();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        for _ in 0..3 {
            let reads = node
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts();
            let actual = node
                .file_consent_controls(&sender.public(), &offers, false)
                .unwrap();
            assert_eq!(
                actual, expected,
                "direct routing preserves exact signed controls and sequences"
            );
            let after = node
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts();
            assert_eq!(
                (after.0 - reads.0, after.1 - reads.1),
                (8, 8),
                "each direct manifest still crosses incoming-offer validation once; group-only checks must not hydrate it a second time"
            );
        }
        assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), changes);
        assert_eq!(database.successful_write_commits(), commits);
    }

    #[test]
    fn direct_consent_scope_with_raw_membership_preserves_group_readiness_fence() {
        let (_directory, node, sender) = consent_offer_fixture(1);
        let offers = node.file_consent_offers(&sender.public()).unwrap();
        assert_eq!(offers.len(), 1);
        let expected = node
            .file_consent_controls(&sender.public(), &offers, false)
            .unwrap();
        assert_eq!(expected.len(), 1);
        let scope = crate::node::conversation::dm_conversation_id(
            &node.identity.public(),
            &sender.public(),
        );
        // A real signed retained membership-kind event is enough to make the
        // namespace ambiguous, even when its payload cannot establish a group.
        let membership = Event::new(
            &sender,
            scope,
            99,
            vec![],
            99,
            1,
            crate::eventlog::EventKind::MembershipChange,
            vec![0],
        );
        node.log.lock().unwrap().append_durable(membership).unwrap();
        assert!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .has_kind(&scope, crate::eventlog::EventKind::MembershipChange,)
                .unwrap()
        );
        let reads = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        // Group content visibility requires checkpoint history readiness when
        // retained membership exists; this scope must not take the DM shortcut.
        assert!(matches!(
            node.file_consent_controls(&sender.public(), &offers, false),
            Err(LogError::StaleCursor)
        ));
        let after = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        assert_eq!(
            (after.0 - reads.0, after.1 - reads.1),
            (1, 1),
            "group readiness must fail after group-offer validation, before the direct incoming-offer read"
        );
        assert_eq!(
            node.file_consent
                .lock()
                .unwrap()
                .published_control(offers[0].1)
                .unwrap(),
            Some(expected[0].clone()),
            "failed group readiness must preserve prior signed evidence"
        );
    }

    #[test]
    fn quiet_file_consent_rotating_iteration_has_bounded_checkpoint_writes() {
        let (_directory, node, sender) = consent_offer_fixture(33);
        let cycle = || {
            let mut seen = std::collections::HashSet::new();
            for _ in 0..6 {
                let controls = node.file_consent_events(&sender.public()).unwrap();
                // Preserve the actual API's existing 33-offer fairness oracle.
                assert!(controls.len() <= 8);
                assert!(
                    controls
                        .iter()
                        .map(|event| bincode::serialized_size(event).unwrap())
                        .sum::<u64>()
                        <= 16 * 1024
                );
                seen.extend(controls.into_iter().map(|event| event.id));
            }
            assert_eq!(
                seen.len(),
                33,
                "one bounded cycle must revisit every retained offer"
            );
            seen
        };
        let expected = cycle();
        let database = node.storage.database();
        let changes = database
            .read(|connection| Ok(connection.total_changes()))
            .unwrap();
        let commits = database.successful_write_commits();
        crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.set(0));
        assert!(
            cycle() == expected,
            "warm rotation must retain the same signed controls"
        );
        assert_eq!(
            database
                .read(|connection| Ok(connection.total_changes()))
                .unwrap(),
            changes,
            "warm multi-page rotation must advance in memory between durable checkpoints"
        );
        assert_eq!(database.successful_write_commits(), commits);
        assert_eq!(
            crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.get()),
            0,
            "cursor-only rotation must not republish an unchanged legacy-writer barrier"
        );
    }

    #[test]
    fn rotating_offer_checkpoint_restarts_advance_and_failed_writes_retry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let peer = [42; 32];
        for expected in 0..3 {
            let mut store = IndexedFileConsentStore::open(&path, "pw").unwrap();
            assert_eq!(store.offer_scan_position(&peer).unwrap(), expected);
            store.fail_writes = true;
            assert!(
                store
                    .advance_offer_scan(&peer, expected, expected + 1)
                    .is_err()
            );
            assert_eq!(store.offer_scan_position(&peer).unwrap(), expected);
            store.fail_writes = false;
            store
                .advance_offer_scan(&peer, expected, expected + 1)
                .unwrap();
            let commits = store.source.profile().database().successful_write_commits();
            store.advance_offer_scan(&peer, expected + 1, 90).unwrap();
            assert_eq!(store.offer_scan_position(&peer).unwrap(), 90);
            assert_eq!(
                store.source.profile().database().successful_write_commits(),
                commits,
                "subsequent runtime rotation must not checkpoint again immediately"
            );
        }
    }

    #[test]
    fn offer_scan_checkpoint_rejects_indirect_writes_and_preserves_decision_changes() {
        let root = tempfile::tempdir().unwrap();
        let mut store = IndexedFileConsentStore::open(&root.path().join("controls"), "pw").unwrap();
        let profile = store.source.profile().clone();
        let database = profile.database();
        let peer = [42; 32];
        database
            .transaction(|c| {
                c.execute_batch(
                    "CREATE TEMP TRIGGER poison_scan AFTER UPDATE ON file_consent_offer_scan
                 BEGIN UPDATE file_consent_counts SET published=published+1; END",
                )?;
                Ok(())
            })
            .unwrap();
        assert!(store.advance_offer_scan(&peer, 0, 1).is_err());
        assert_eq!(store.offer_scan_position(&peer).unwrap(), 0);
        database
            .transaction(|c| {
                let rows: i64 =
                    c.query_row("SELECT count(*) FROM file_consent_offer_scan", [], |r| {
                        r.get(0)
                    })?;
                assert_eq!(
                    rows, 0,
                    "failed checkpoint must roll back the initial insert"
                );
                c.execute_batch("DROP TRIGGER poison_scan")?;
                Ok(())
            })
            .unwrap();

        let before = database.work_hint_stamp().unwrap().unwrap();
        let epoch = database.source_epoch();
        store.advance_offer_scan(&peer, 0, 1).unwrap();
        assert_eq!(store.durable_offer_scan_position(&peer).unwrap(), 1);
        assert_eq!(database.work_hint_stamp().unwrap(), Some(before));
        assert_eq!(database.source_epoch(), epoch);
        let manifest = EventId::new([7; 32]);
        store
            .observe_remote_decision(manifest, ReceiveDecision::Declined)
            .unwrap();
        store.advance_offer_scan(&[43; 32], 0, 2).unwrap();
        assert_ne!(database.work_hint_stamp().unwrap(), Some(before));
        assert_ne!(database.source_epoch(), epoch);
        assert_eq!(
            store.remote_decision(manifest).unwrap(),
            Some(ReceiveDecision::Declined)
        );
    }

    #[test]
    fn rotating_old_offers_never_checkpoint_backwards_or_rewrite_old_watermark() {
        let root = tempfile::tempdir().unwrap();
        let mut store = IndexedFileConsentStore::open(&root.path().join("controls"), "pw").unwrap();
        let peer = [42; 32];
        store.advance_offer_scan(&peer, 0, 100).unwrap();
        let profile = store.source.profile().clone();
        let database = profile.database();
        let commits = database.successful_write_commits();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let reprepares = || {
            database
                .read(|c| {
                    let mut probe = c.prepare_cached("SELECT 1")?;
                    probe.query_row([], |_| Ok(()))?;
                    Ok(probe.reset_status(rusqlite::StatementStatus::RePrepare))
                })
                .unwrap()
        };
        reprepares();
        let mut before = 100;
        for after in [20, 40, 80, 100, 20, 40, 80, 100] {
            store.offer_scans.get_mut(&peer).unwrap().checkpoint_at -=
                OFFER_SCAN_CHECKPOINT_INTERVAL;
            store.advance_offer_scan(&peer, before, after).unwrap();
            assert_eq!(store.offer_scan_position(&peer).unwrap(), after);
            before = after;
        }
        assert_eq!(store.durable_offer_scan_position(&peer).unwrap(), 100);
        assert_eq!(
            reprepares(),
            0,
            "volatile rotation must leave cached statements warm"
        );
        assert_eq!(
            database.successful_write_commits(),
            commits,
            "old discovery rotation is not durable progress"
        );
        assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), changes);
        store.advance_offer_scan(&peer, 100, 120).unwrap();
        assert_eq!(store.durable_offer_scan_position(&peer).unwrap(), 120);
    }

    #[test]
    fn rotating_offer_checkpoint_due_failure_preserves_runtime_and_retries() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let peer = [42; 32];
        let mut store = IndexedFileConsentStore::open(&path, "pw").unwrap();
        store.advance_offer_scan(&peer, 0, 1).unwrap();
        store.fail_writes = true;
        store.advance_offer_scan(&peer, 1, 2).unwrap();
        assert_eq!(store.offer_scan_position(&peer).unwrap(), 2);
        store.offer_scans.get_mut(&peer).unwrap().checkpoint_at -= OFFER_SCAN_CHECKPOINT_INTERVAL;
        assert!(store.advance_offer_scan(&peer, 2, 3).is_err());
        assert_eq!(store.offer_scan_position(&peer).unwrap(), 2);
        store.fail_writes = false;
        store.advance_offer_scan(&peer, 2, 3).unwrap();
        drop(store);
        let reopened = IndexedFileConsentStore::open(&path, "pw").unwrap();
        assert_eq!(reopened.offer_scan_position(&peer).unwrap(), 3);
    }

    #[test]
    fn rotating_offer_checkpoint_recovers_from_another_writer_and_fences_barrier() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let peer = [42; 32];
        let mut first = IndexedFileConsentStore::open(&path, "pw").unwrap();
        first.advance_offer_scan(&peer, 0, 1).unwrap();
        first.advance_offer_scan(&peer, 1, 90).unwrap();
        let mut second =
            IndexedFileConsentStore::from_profile(first.source.profile().clone(), &path, "pw")
                .unwrap();
        second.advance_offer_scan(&peer, 1, 2).unwrap();
        assert!(matches!(
            first.advance_offer_scan(&peer, 90, 91),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(first.offer_scan_position(&peer).unwrap(), 2);
        first.advance_offer_scan(&peer, 2, 3).unwrap();
        assert_eq!(first.offer_scan_position(&peer).unwrap(), 3);
        let barrier = std::fs::read(&path).unwrap();
        std::fs::write(&path, vec![0; barrier.len()]).unwrap();
        assert!(first.offer_scan_position(&peer).is_err());
        assert!(first.advance_offer_scan(&peer, 3, 4).is_err());
        std::fs::write(&path, barrier).unwrap();
        assert_eq!(first.offer_scan_position(&peer).unwrap(), 3);
    }

    #[test]
    fn rotating_offer_checkpoint_cache_bounds_peers_without_losing_restart_progress() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let mut store = IndexedFileConsentStore::open(&path, "pw").unwrap();
        for number in 0..=OFFER_SCAN_RUNTIME_LIMIT {
            let mut peer = [0; 32];
            peer[..8].copy_from_slice(&(number as u64).to_be_bytes());
            store.advance_offer_scan(&peer, 0, 1).unwrap();
            store.advance_offer_scan(&peer, 1, 90).unwrap();
            assert!(store.offer_scans.len() <= OFFER_SCAN_RUNTIME_LIMIT);
        }
        // The evicted first peer resumes from its durable hint, and its next
        // admitted page immediately checkpoints, preserving restart fairness.
        let peer = [0; 32];
        assert_eq!(store.offer_scan_position(&peer).unwrap(), 1);
        store.advance_offer_scan(&peer, 1, 2).unwrap();
        assert_eq!(store.offer_scans.len(), OFFER_SCAN_RUNTIME_LIMIT);
        drop(store);
        let reopened = IndexedFileConsentStore::open(&path, "pw").unwrap();
        assert_eq!(reopened.offer_scan_position(&peer).unwrap(), 2);
    }

    #[test]
    fn indexed_file_consent_migrates_exact_controls_and_reopens_without_frames() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let recipient = DeviceIdentity::generate();
        let payload = payload(&recipient, 1);
        let first = payload.event(&recipient, 1).unwrap();
        let mut later = payload.clone();
        later.decision = ReceiveDecision::Declined;
        let declined = later.event(&recipient, 2).unwrap();
        let (mut legacy, _) = EncryptedRecordLog::<Record>::open(&path, "pw", MAGIC).unwrap();
        for record in [
            Record::Published(first.clone()),
            Record::Received(first.clone()),
            Record::Received(declined.clone()),
            Record::Observed {
                manifest: payload.manifest,
                decision: ReceiveDecision::Pending,
            },
        ] {
            legacy.append_durable(&record).unwrap();
        }
        drop(legacy);
        let old = IndexedFileConsentStore::open(&path, "pw").unwrap();
        assert_eq!(
            old.published_control(payload.manifest).unwrap().unwrap().id,
            first.id
        );
        assert_eq!(
            old.received_control(payload.manifest).unwrap().unwrap().id,
            declined.id
        );
        assert_eq!(
            old.remote_decision(payload.manifest).unwrap(),
            Some(ReceiveDecision::Pending)
        );
        assert_eq!(old.published_generation(payload.manifest).unwrap(), None);
        drop(old);
        crate::storage::record_log::frame_observations::reset();
        let mut reopened = IndexedFileConsentStore::open(&path, "pw").unwrap();
        assert_eq!(
            crate::storage::record_log::frame_observations::maximum_capacity(),
            0
        );
        assert!(!reopened.receive_control(first).unwrap());
        assert_eq!(
            reopened.remote_decision(payload.manifest).unwrap(),
            Some(ReceiveDecision::Pending)
        );
        assert!(reopened.receive_direct_control(declined).unwrap());
        assert_eq!(
            reopened.remote_decision(payload.manifest).unwrap(),
            Some(ReceiveDecision::Declined)
        );
    }
    #[test]
    fn indexed_file_consent_adoption_preserves_prior_work_and_fences_old_handles() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let mut a = IndexedFileConsentStore::open(&path, "pw").unwrap();
        let profile = a.source.profile().clone();
        let recipient = DeviceIdentity::generate();
        let payload = payload(&recipient, 2);
        let event = payload.event(&recipient, 1).unwrap();
        a.receive_control(event.clone()).unwrap();
        a.publish_control(event.clone(), 8).unwrap();
        let peer = recipient.public().ed25519_pub;
        a.advance_offer_scan(&peer, 0, 91).unwrap();
        assert!(matches!(
            a.advance_offer_scan(&peer, 0, 92),
            Err(LogError::StaleCursor)
        ));
        a.offer_scans.get_mut(&peer).unwrap().checkpoint_at -= OFFER_SCAN_CHECKPOINT_INTERVAL;
        a.fail_writes = true;
        assert!(a.advance_offer_scan(&peer, 91, 92).is_err());
        a.fail_writes = false;
        assert_eq!(a.offer_scan_position(&peer).unwrap(), 91);
        assert_eq!(
            a.remote_decision(payload.manifest).unwrap(),
            Some(ReceiveDecision::Accepted)
        );
        assert!(a.received_completion(payload.manifest).unwrap().is_none());
        let first = Account::from_secret_bytes([89; 32]);
        let second = Account::generate();
        participant::prepare_adoption(profile.database(), &first.public(), &second.public())
            .unwrap();
        participant::finish_adoption(profile.database(), &second.public()).unwrap();
        let mut b = IndexedFileConsentStore::from_profile(profile.clone(), &path, "pw").unwrap();
        assert!(matches!(
            a.received_completion(payload.manifest),
            Err(LogError::StaleCursor)
        ));
        assert!(a.last_incomplete.get().is_none());
        assert!(matches!(
            a.remote_decision(payload.manifest),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(b.remote_decision(payload.manifest).unwrap(), None);
        assert_eq!(b.offer_scan_position(&peer).unwrap(), 0);
        b.advance_offer_scan(&peer, 0, 17).unwrap();
        assert!(matches!(
            a.offer_scan_position(&peer),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(b.received_control(payload.manifest).unwrap(), None);
        b.observe_remote_decision(payload.manifest, ReceiveDecision::Declined)
            .unwrap();
        participant::prepare_adoption(profile.database(), &second.public(), &first.public())
            .unwrap();
        participant::finish_adoption(profile.database(), &first.public()).unwrap();
        let resumed = IndexedFileConsentStore::from_profile(profile, &path, "pw").unwrap();
        assert_eq!(resumed.offer_scan_position(&peer).unwrap(), 91);
        assert!(matches!(
            a.advance_offer_scan(&peer, 91, 92),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(
            resumed.remote_decision(payload.manifest).unwrap(),
            Some(ReceiveDecision::Accepted)
        );
        assert_eq!(
            resumed.received_control(payload.manifest).unwrap().unwrap(),
            event
        );
        assert_eq!(
            resumed.published_generation(payload.manifest).unwrap(),
            Some(8),
            "qualified durable policy generation must survive reopening"
        );
        assert!(
            matches!(
                a.receive_control(payload.event(&recipient, 2).unwrap()),
                Err(LogError::StaleCursor)
            ),
            "A→B→A does not revive the first A writer"
        );
    }
    #[test]
    fn relay_consent_rechecks_sequence_after_offer_lookup() {
        let root = tempfile::tempdir().unwrap();
        let mut store = IndexedFileConsentStore::open(&root.path().join("controls"), "pw").unwrap();
        let recipient = DeviceIdentity::generate();
        let mut decision = payload(&recipient, 1);
        let event = decision.event(&recipient, 1).unwrap();
        let candidate = SignedControl::open(&event).unwrap();
        assert!(store.relay_control_needed(&candidate).unwrap());

        // Another reader received a newer answer during unlocked eligibility work.
        decision.decision = ReceiveDecision::Declined;
        let newer = decision.event(&recipient, 2).unwrap();
        assert!(store.receive_control(newer.clone()).unwrap());
        assert!(!store.commit_received_control(&candidate, false).unwrap());
        assert!(!store.relay_control_needed(&candidate).unwrap());
        assert_eq!(
            store.received_control(decision.manifest).unwrap(),
            Some(newer)
        );
        assert_eq!(
            store.remote_decision(decision.manifest).unwrap(),
            Some(ReceiveDecision::Declined)
        );
    }

    #[test]
    fn indexed_file_consent_rolls_back_control_and_quota_on_decision_failure() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let mut store = IndexedFileConsentStore::open(&path, "pw").unwrap();
        store.limit = 1;
        let recipient = DeviceIdentity::generate();
        let first = payload(&recipient, 3);
        let event = first.event(&recipient, 1).unwrap();
        let profile = store.source.profile().clone();
        profile.database().transaction(|c|{c.execute_batch("CREATE TRIGGER reject_consent BEFORE INSERT ON file_consent_decisions BEGIN SELECT RAISE(ABORT,'injected consent failure'); END")?;Ok(())}).unwrap();
        assert!(store.receive_control(event.clone()).is_err());
        assert!(store.received_control(first.manifest).unwrap().is_none());
        profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER reject_consent")?;
                Ok(())
            })
            .unwrap();
        assert!(store.receive_control(event).unwrap());
        let second = payload(&recipient, 4);
        assert!(
            store
                .receive_control(second.event(&recipient, 1).unwrap())
                .is_err()
        );
        assert!(store.received_control(second.manifest).unwrap().is_none());
        assert_eq!(
            store.remote_decision(first.manifest).unwrap(),
            Some(ReceiveDecision::Accepted)
        );
        drop(store);
        drop(profile);
        let reopened = IndexedFileConsentStore::open(&path, "pw").unwrap();
        assert_eq!(
            reopened.remote_decision(first.manifest).unwrap(),
            Some(ReceiveDecision::Accepted)
        );
    }
    #[test]
    fn signed_attachment_receipts_are_paged_by_exact_manifest_and_device() {
        let root = tempfile::tempdir().unwrap();
        let mut store = IndexedFileConsentStore::open(&root.path().join("controls"), "pw").unwrap();
        let mut expected = Vec::new();
        for index in 0..18 {
            let device = DeviceIdentity::generate();
            let mut receipt = payload(&device, if index == 17 { 2 } else { 1 });
            assert!(
                store
                    .receive_control(receipt.event(&device, 1).unwrap())
                    .unwrap()
            );
            if index % 2 == 0 {
                receipt.decision = ReceiveDecision::Declined;
                assert!(
                    store
                        .receive_control(receipt.event(&device, 2).unwrap())
                        .unwrap()
                );
            }
            if index != 17 {
                expected.push(receipt);
            }
        }
        expected.sort_by_key(|receipt| receipt.recipient.ed25519_pub);
        let manifest = EventId::new([1; 32]);
        use crate::storage::database::observations::READ_GUARDS;
        let mut peers: Vec<_> = expected.iter().map(|d| d.recipient.clone()).collect();
        assert!(store.admission_snapshots(manifest, &peers).is_err());
        peers.truncate(16);
        peers.reverse();
        let before = READ_GUARDS.get();
        let snapshots = store.admission_snapshots(manifest, &peers).unwrap();
        assert_eq!(READ_GUARDS.get() - before, 1);
        assert!(
            snapshots
                .into_iter()
                .map(|s| s.unwrap().unwrap().1)
                .eq(expected[..16].iter().rev().cloned())
        );
        peers[1].x25519_pub[0] ^= 1;
        peers[2] = DeviceIdentity::generate().public();
        let snapshots = store.admission_snapshots(manifest, &peers).unwrap();
        assert!(matches!(snapshots[0], Ok(Some(_))));
        assert!(snapshots[1].is_err());
        assert!(matches!(snapshots[2], Ok(None)));
        let (first, next) = store.received_decisions_page(manifest, None).unwrap();
        assert!(
            first
                .into_iter()
                .map(|row| row.decision)
                .eq(expected[..16].iter().cloned())
        );
        assert_eq!(next, Some(expected[15].recipient.ed25519_pub));
        let (tail, end) = store.received_decisions_page(manifest, next).unwrap();
        assert!(
            tail.into_iter()
                .map(|row| row.decision)
                .eq(expected[16..].iter().cloned())
        );
        assert!(end.is_none());
    }

    #[test]
    fn admission_page_bounds_pairs_and_isolates_errors_in_manifest_order() {
        use crate::storage::database::observations::READ_GUARDS;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let mut store = IndexedFileConsentStore::open(&path, "pw").unwrap();
        let first = DeviceIdentity::generate();
        let second = DeviceIdentity::generate();
        let peers = [first.public(), second.public()];
        let manifests = [2, 1, 3, 4, 5, 6, 7, 8, 9].map(|n| EventId::new([n; 32]));
        let mut save = |recipient: &DeviceIdentity, number| {
            let decision = payload(recipient, number);
            let event = decision.event(recipient, 1).unwrap();
            let id = event.id;
            assert!(store.receive_control(event).unwrap());
            Some((id, decision))
        };
        let expected = [None, save(&second, 2), save(&first, 1), save(&second, 1)];

        let before = READ_GUARDS.get();
        assert!(store.admission_page(&manifests, &peers).is_err());
        assert_eq!(READ_GUARDS.get(), before);
        let page = store.admission_page(&manifests[..8], &peers).unwrap();
        assert_eq!(READ_GUARDS.get() - before, 1);
        assert_eq!(store.admission_batches.get(), 1);
        assert_eq!(store.decision_snapshot_reads.get(), 16);
        assert_eq!(page.len(), 16);
        assert!(page[4..].iter().all(|row| matches!(row, Ok(None))));
        assert!(page.into_iter().take(4).map(Result::unwrap).eq(expected));

        let mut changed = peers.clone();
        changed[1].x25519_pub[0] ^= 1;
        let page = store.admission_page(&manifests[..2], &changed).unwrap();
        assert!(matches!(page[0], Ok(None)));
        assert!(page[1].is_err());
        assert!(matches!(page[2], Ok(Some(_))));
        assert!(page[3].is_err());

        // An empty product needs no source. Every nonempty page must reopen it.
        std::fs::remove_file(&path).unwrap();
        let before = READ_GUARDS.get();
        assert!(store.admission_page(&[], &peers).unwrap().is_empty());
        assert!(store.admission_page(&manifests, &[]).unwrap().is_empty());
        assert!(store.admission_page(&manifests[..2], &peers).is_err());
        assert_eq!(READ_GUARDS.get(), before);
    }

    #[test]
    fn file_completion_reuses_only_an_unchanged_negative_lookup() {
        use crate::storage::database::observations::READ_GUARDS;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let store = IndexedFileConsentStore::open(&path, "pw").unwrap();
        let profile = store.source.profile().clone();
        let mut writer =
            IndexedFileConsentStore::from_profile(profile.clone(), &path, "pw").unwrap();
        let recipient = DeviceIdentity::generate();
        let mut decision = payload(&recipient, 5);
        let manifest = decision.manifest;
        let steps = || {
            profile
                .database()
                .read(|c| {
                    Ok(c.prepare_cached(UNIQUE_RECIPIENT_SQL)?
                        .get_status(rusqlite::StatementStatus::VmStep))
                })
                .unwrap()
        };
        let check_negative = || {
            let cold = steps();
            assert!(store.received_completion(manifest).unwrap().is_none());
            let warm = steps();
            assert!(warm > cold);
            let guards = READ_GUARDS.get();
            for _ in 0..64 {
                assert!(store.received_completion(manifest).unwrap().is_none());
            }
            assert_eq!(READ_GUARDS.get() - guards, 64, "owner checks remain live");
            assert_eq!(steps(), warm, "repeated recipient selection");
        };
        check_negative();
        assert!(
            store
                .received_completion(EventId::new([99; 32]))
                .unwrap()
                .is_none()
        );
        check_negative();
        writer
            .receive_control(decision.event(&recipient, 1).unwrap())
            .unwrap();
        check_negative();
        let barrier = std::fs::read(&path).unwrap();
        std::fs::write(&path, vec![0; barrier.len()]).unwrap();
        assert!(store.received_completion(manifest).is_err());
        assert!(store.last_incomplete.get().is_none());
        std::fs::write(&path, barrier).unwrap();
        check_negative();
        decision.completion = Some(EventId::new([3; 32]));
        writer
            .receive_control(decision.event(&recipient, 2).unwrap())
            .unwrap();
        for _ in 0..2 {
            let before = steps();
            let current = store.received_completion(manifest).unwrap().unwrap();
            assert_eq!(current.completion, decision.completion);
            assert!(steps() > before, "never cache a positive receipt");
        }
        let other = DeviceIdentity::generate();
        decision.recipient = other.public();
        writer
            .receive_control(decision.event(&other, 1).unwrap())
            .unwrap();
        check_negative();
    }

    #[test]
    fn relay_decision_reuses_only_one_unchanged_manifest_and_follows_other_writers() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let store = IndexedFileConsentStore::open(&path, "pw").unwrap();
        let profile = store.source.profile().clone();
        let mut writer =
            IndexedFileConsentStore::from_profile(profile.clone(), &path, "pw").unwrap();
        let recipient = DeviceIdentity::generate();
        let mut decision = payload(&recipient, 5);
        let manifest = decision.manifest;
        let steps = || {
            profile
                .database()
                .read(|c| {
                    Ok(c.prepare_cached(REMOTE_DECISION_SQL)?
                        .get_status(rusqlite::StatementStatus::VmStep))
                })
                .unwrap()
        };
        let check = |expected| {
            assert_eq!(store.remote_decision(manifest).unwrap(), expected);
            let before = steps();
            assert!(before > 0);
            for _ in 0..64 {
                assert_eq!(store.remote_decision(manifest).unwrap(), expected);
            }
            assert_eq!(steps(), before, "unchanged manifest repeated decision SQL");
        };
        check(None);
        assert!(
            writer
                .receive_control(decision.event(&recipient, 1).unwrap())
                .unwrap()
        );
        check(Some(ReceiveDecision::Accepted));
        let before = steps();
        assert_eq!(store.remote_decision(EventId::new([99; 32])).unwrap(), None);
        assert!(steps() > before);
        let other = steps();
        check(Some(ReceiveDecision::Accepted));
        assert!(steps() > other);
        decision.decision = ReceiveDecision::Declined;
        assert!(
            writer
                .receive_direct_control(decision.event(&recipient, 1).unwrap())
                .unwrap()
        );
        check(Some(ReceiveDecision::Declined));
    }

    #[test]
    fn indexed_file_consent_equal_direct_revision_preserves_first_signed_evidence() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("controls");
        let mut store = IndexedFileConsentStore::open(&path, "pw").unwrap();
        let recipient = DeviceIdentity::generate();
        let first = payload(&recipient, 5);
        let event = first.event(&recipient, 1).unwrap();
        assert!(store.receive_control(event.clone()).unwrap());
        let mut conflicting = first.clone();
        conflicting.decision = ReceiveDecision::Declined;
        assert!(
            !store
                .receive_control(conflicting.event(&recipient, 1).unwrap())
                .unwrap()
        );
        assert!(
            store
                .receive_direct_control(conflicting.event(&recipient, 1).unwrap())
                .unwrap()
        );
        assert_eq!(
            store.received_control(first.manifest).unwrap().unwrap(),
            event
        );
        assert_eq!(
            store.remote_decision(first.manifest).unwrap(),
            Some(ReceiveDecision::Declined)
        );
        drop(store);
        let reopened = IndexedFileConsentStore::open(&path, "pw").unwrap();
        assert_eq!(
            reopened.received_control(first.manifest).unwrap().unwrap(),
            event
        );
        assert_eq!(
            reopened.remote_decision(first.manifest).unwrap(),
            Some(ReceiveDecision::Declined)
        );
    }
    #[test]
    fn selected_received_decision_reuses_proof_but_observes_replacement_and_failure() {
        use crate::node::file_consent::signature_observations;
        let directory = tempfile::tempdir().unwrap();
        let mut store =
            IndexedFileConsentStore::open(&directory.path().join("controls"), "pw").unwrap();
        let recipient = DeviceIdentity::generate();
        let mut decision = payload(&recipient, 1);
        store
            .receive_control(decision.event(&recipient, 1).unwrap())
            .unwrap();
        assert!(
            store
                .received_decision_for(decision.manifest, &recipient.public())
                .unwrap()
                == Some(decision.clone())
        );
        let changes = store
            .source
            .profile()
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap();
        signature_observations::reset();
        let expected_event = store
            .received_control_for(decision.manifest, &recipient.public())
            .unwrap()
            .unwrap()
            .id;
        for _ in 0..8 {
            assert!(
                store
                    .received_decision_snapshot_for(decision.manifest, &recipient.public())
                    .unwrap()
                    == Some((expected_event, decision.clone()))
            );
        }
        assert_eq!(signature_observations::count(), 0);
        assert_eq!(
            store
                .source
                .profile()
                .database()
                .read(|c| Ok(c.total_changes()))
                .unwrap(),
            changes
        );
        let mut wrong_binding = recipient.public();
        wrong_binding.x25519_pub[0] ^= 1;
        assert!(
            store
                .received_decision_for(decision.manifest, &wrong_binding)
                .is_err()
        );
        assert!(
            store
                .received_decision_for(decision.manifest, &DeviceIdentity::generate().public())
                .unwrap()
                .is_none()
        );
        decision.decision = ReceiveDecision::Declined;
        let current = decision.event(&recipient, 2).unwrap();
        store.receive_control(current.clone()).unwrap();
        assert!(
            store
                .received_decision_for(decision.manifest, &recipient.public())
                .unwrap()
                == Some(decision.clone())
        );
        let mut forged = current.clone();
        forged.sig[0] ^= 1;
        let forged_body = body(&forged).unwrap();
        store
            .source
            .profile()
            .database()
            .transaction(|c| {
                c.execute("UPDATE file_consent_received SET body=?1", [forged_body])?;
                Ok(())
            })
            .unwrap();
        assert!(
            store
                .received_decision_for(decision.manifest, &recipient.public())
                .is_err(),
            "warm proof cannot hide changed or corrupt selected bytes"
        );
        store
            .source
            .profile()
            .database()
            .transaction(|c| {
                c.execute(
                    "UPDATE file_consent_received SET body=?1",
                    [body(&current)?],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(
            store
                .received_decision_for(decision.manifest, &recipient.public())
                .unwrap()
                == Some(decision.clone())
        );
        store
            .source
            .profile()
            .database()
            .transaction(|c| {
                c.execute("DELETE FROM file_consent_received", [])?;
                Ok(())
            })
            .unwrap();
        assert!(
            store
                .received_decision_for(decision.manifest, &recipient.public())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn indexed_verified_control_memo_is_bounded_and_rechecks_requested_identity() {
        use crate::node::file_consent::signature_observations;
        let root = tempfile::tempdir().unwrap();
        let store = IndexedFileConsentStore::open(&root.path().join("controls"), "pw").unwrap();
        let recipient = DeviceIdentity::generate();
        let decision = payload(&recipient, 1);
        let first = decision.event(&recipient, 1).unwrap();
        let first_body = body(&first).unwrap();
        let recipient_key = recipient.public().ed25519_pub;
        let (decoded, verified) = store
            .decode_control(&first_body, decision.manifest, Some(&recipient_key))
            .unwrap();
        assert_eq!(decoded, first);
        assert!(verified == decision);
        signature_observations::reset();
        for _ in 0..3 {
            let (decoded, verified) = store
                .decode_control(&first_body, decision.manifest, Some(&recipient_key))
                .unwrap();
            assert_eq!(decoded, first);
            assert!(verified == decision);
        }
        assert_eq!(signature_observations::count(), 0);
        let wrong_recipient = DeviceIdentity::generate().public().ed25519_pub;
        assert!(
            store
                .decode_control(&first_body, EventId::new([254; 32]), Some(&recipient_key))
                .is_err()
        );
        assert!(
            store
                .decode_control(&first_body, decision.manifest, Some(&wrong_recipient))
                .is_err()
        );
        assert_eq!(
            signature_observations::count(),
            0,
            "warm intrinsic verification must still reject a different requested manifest or recipient"
        );
        // Distinct correctly signed revisions have the same Decision payload but
        // different complete Event bytes; they occupy distinct bounded entries.
        for revision in 2..=VERIFIED_CONTROL_LIMIT as u64 + 1 {
            let event = decision.event(&recipient, revision).unwrap();
            let (decoded, verified) = store
                .decode_control(
                    &body(&event).unwrap(),
                    decision.manifest,
                    Some(&recipient_key),
                )
                .unwrap();
            assert_eq!(decoded, event);
            assert!(verified == decision);
            assert!(store.verified_controls.borrow().decisions.len() <= VERIFIED_CONTROL_LIMIT);
            assert!(store.verified_controls.borrow().order.len() <= VERIFIED_CONTROL_LIMIT);
        }
        assert_eq!(
            store.verified_controls.borrow().decisions.len(),
            VERIFIED_CONTROL_LIMIT
        );
        assert_eq!(
            store.verified_controls.borrow().order.len(),
            VERIFIED_CONTROL_LIMIT
        );
        signature_observations::reset();
        let (decoded, verified) = store
            .decode_control(&first_body, decision.manifest, Some(&recipient_key))
            .unwrap();
        assert_eq!(decoded, first);
        assert!(verified == decision);
        assert_eq!(
            signature_observations::count(),
            1,
            "FIFO eviction must require genuine signature verification before restoring a positive entry"
        );
        assert_eq!(
            store.verified_controls.borrow().decisions.len(),
            VERIFIED_CONTROL_LIMIT
        );
        assert_eq!(
            store.verified_controls.borrow().order.len(),
            VERIFIED_CONTROL_LIMIT
        );
        signature_observations::reset();
        store
            .decode_control(&first_body, decision.manifest, Some(&recipient_key))
            .unwrap();
        assert_eq!(signature_observations::count(), 0);
    }
}
