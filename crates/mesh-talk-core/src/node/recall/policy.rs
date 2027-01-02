//! Account-scoped consent and signed group policy references. A change never
//! updates transcript rows. Only a verified peer control or local admission
//! can contribute one side of a private agreement.
use super::super::{DmRoute, Node, NodeError, conversation::account_conversation_id};
use crate::eventlog::{ConversationId, EventId, EventKind, LogError};
use crate::identity::{account::AccountPublic, device::DeviceIdentity};
use crate::node::account_documents::{
    AccountDocumentDomain, AccountDocumentKey, AccountDocumentMeta,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// V1 never established bilateral finality. Its unsigned, device-local
// acceptance cache must not silently authorize a V2 conversation on upgrade.
const MAGIC: &[u8] = b"MTRP2";
// A device-specific file parent carries no authority on its own.
const FILE_LINK: &[u8] = b"MTRB2";
const MAX_CLOCK: u64 = 9_007_199_254_740_991;
const SCHEMA:&str="
CREATE TABLE recall_agreements(host BLOB NOT NULL,round INTEGER NOT NULL,proposal BLOB NOT NULL,proposer TEXT NOT NULL,grant_id BLOB NOT NULL,requested INTEGER NOT NULL,agreed_at INTEGER,confirmed INTEGER,stopped INTEGER,cancelled INTEGER NOT NULL,PRIMARY KEY(host,round,proposal,proposer)) WITHOUT ROWID;
CREATE TABLE recall_stops(host BLOB NOT NULL,round INTEGER NOT NULL,wall INTEGER NOT NULL,PRIMARY KEY(host,round)) WITHOUT ROWID;
CREATE INDEX recall_unconfirmed ON recall_agreements(proposer,host,grant_id) WHERE requested=1 AND agreed_at IS NOT NULL AND confirmed IS NULL AND stopped IS NULL;
CREATE INDEX recall_ended ON recall_agreements(host,stopped,round) WHERE stopped IS NOT NULL;
CREATE INDEX recall_open ON recall_agreements(host,round) WHERE stopped IS NULL;
CREATE UNIQUE INDEX recall_grants ON recall_agreements(host,grant_id);
CREATE INDEX recall_current ON recall_agreements(host,round,proposal,proposer) WHERE requested=1;
CREATE INDEX recall_history ON recall_agreements(host,round,proposal,proposer) WHERE requested=1 AND agreed_at IS NOT NULL AND confirmed>=agreed_at AND cancelled=0;
CREATE TABLE recall_links(host BLOB NOT NULL,device BLOB NOT NULL,grant_id BLOB NOT NULL,event BLOB NOT NULL,PRIMARY KEY(host,device,grant_id,event)) WITHOUT ROWID;
CREATE INDEX recall_link_event ON recall_links(host,event);
CREATE TABLE recall_publications(fact BLOB NOT NULL,device BLOB NOT NULL,payload BLOB NOT NULL,recipient TEXT NOT NULL,PRIMARY KEY(fact,device)) WITHOUT ROWID;
CREATE INDEX recall_publication_peer ON recall_publications(recipient,device);
CREATE TABLE recall_projection(id INTEGER PRIMARY KEY,digest BLOB NOT NULL);
";
pub(super) fn initialize(c: &Connection) -> Result<(), LogError> {
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='recall_agreements')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        c.execute_batch(SCHEMA)?;
    }
    crate::storage::profile::manifest::validate_ddl(c, SCHEMA)
}
#[derive(Clone, Debug, Serialize, Deserialize, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecallDecision {
    Request,
    Accept,
    Decline,
    Cancel,
    Stop,
    Enable,
}
#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct RecallPolicy {
    pub revision: Option<String>,
    pub enabled: bool,
    pub pending: bool,
    pub incoming: bool,
    pub confirming: bool,
    pub can_manage: bool,
    pub loading: bool,
    pub changes: Vec<(u64, bool)>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Control {
    route: DmRoute,
    round: i64,
    proposal: [u8; 16],
    proposer: String,
    action: RecallDecision,
    wall: u64,
}
impl Control {
    fn grant(&self) -> [u8; 16] {
        let mut hash = Sha256::new();
        hash.update(MAGIC);
        hash.update(self.proposer.as_bytes());
        hash.update(self.round.to_be_bytes());
        hash.update(self.proposal);
        hash.update(self.host().as_bytes());
        hash.finalize()[..16].try_into().expect("digest prefix")
    }
    fn valid(&self, actor: &str, own: &str) -> bool {
        let a = &self.route.sender_account;
        let b = &self.route.recipient_account;
        a == actor
            && a != b
            && (a == own || b == own)
            && self.round > 0
            && self.round < (1_i64 << 52)
            && self.wall > 0
            && self.wall < MAX_CLOCK
            && [a, b].iter().all(|id| {
                id.len() == 32
                    && id
                        .bytes()
                        .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
            })
            && match self.action {
                RecallDecision::Request | RecallDecision::Cancel => a == &self.proposer,
                RecallDecision::Accept | RecallDecision::Decline => b == &self.proposer,
                RecallDecision::Stop => a == &self.proposer || b == &self.proposer,
                RecallDecision::Enable => a == &self.proposer,
            }
    }
    fn host(&self) -> ConversationId {
        account_conversation_id(&self.route.sender_account, &self.route.recipient_account)
    }
}
// The inner account signature travels unchanged between certified siblings.
// The envelope's device signature authenticates transport, never the grant ID.
#[derive(Serialize, Deserialize)]
struct Fact {
    control: Control,
    public: [u8; 32],
    signature: Vec<u8>,
}
impl Fact {
    fn message(control: &Control) -> Vec<u8> {
        let mut m = MAGIC.to_vec();
        m.extend(serde_json::to_vec(control).expect("control"));
        m
    }
    fn new(node: &Node, control: Control) -> Self {
        let signature = node.account.sign(&Self::message(&control)).to_vec();
        Self {
            control,
            signature,
            public: node.account.public().ed25519_pub,
        }
    }
    fn decode(bytes: &[u8], own: &str) -> Option<Self> {
        if bytes.len() > 2048 {
            return None;
        }
        let fact: Self = serde_json::from_slice(bytes).ok()?;
        let actor = AccountPublic {
            ed25519_pub: fact.public,
        }
        .account_id();
        (fact.control.valid(&actor, own)
            && DeviceIdentity::verify(
                &fact.public,
                &Self::message(&fact.control),
                &fact.signature.as_slice().try_into().ok()?,
            ))
        .then_some(fact)
    }
    fn id(&self) -> [u8; 32] {
        Self::decision_id(self.control.grant(), self.public, self.control.action)
    }
    fn decision_id(grant: [u8; 16], public: [u8; 32], action: RecallDecision) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(grant);
        h.update(public);
        h.update(serde_json::to_vec(&action).expect("decision"));
        h.finalize().into()
    }
    fn key(&self) -> AccountDocumentKey {
        AccountDocumentKey::RecallAgreement {
            fact: hex::encode(self.id()),
        }
    }
}
pub(in crate::node) fn valid_fact(meta: &AccountDocumentMeta, bytes: &[u8]) -> bool {
    let own = AccountPublic {
        ed25519_pub: meta.account_public,
    }
    .account_id();
    !meta.tombstone
        && Fact::decode(bytes, &own)
            .is_some_and(|f| f.key() == meta.key && meta.revision == MAX_CLOCK - f.control.wall)
}
struct Round {
    round: i64,
    proposal: [u8; 16],
    proposer: String,
    accepted: Option<[u8; 16]>,
    agreed_at: Option<u64>,
    stopped: bool,
}
fn current(c: &Connection, host: ConversationId) -> Result<Option<Round>, LogError> {
    let sql = "SELECT round,proposal,proposer,
        CASE WHEN agreed_at IS NOT NULL AND confirmed>=agreed_at AND NOT cancelled THEN grant_id END,
        agreed_at,stopped IS NOT NULL FROM recall_agreements
        WHERE host=?1 AND requested=1 ORDER BY round DESC,proposal DESC,proposer DESC LIMIT 1";
    Ok(c.prepare_cached(sql)?
        .query_row([host.as_bytes().as_slice()], |r| {
            Ok(Round {
                round: r.get(0)?,
                proposal: r.get(1)?,
                proposer: r.get(2)?,
                accepted: r.get(3)?,
                agreed_at: r.get::<_, Option<i64>>(4)?.map(|wall| wall as u64),
                stopped: r.get(5)?,
            })
        })
        .optional()?)
}
impl Round {
    fn view(&self, own: &str) -> RecallPolicy {
        let enabled = self.accepted.is_some() && !self.stopped;
        let pending = !self.stopped && !enabled;
        RecallPolicy {
            revision: Some(format!(
                "{}:{}:{}:{}:{}:{}",
                self.round,
                hex::encode(self.proposal),
                self.proposer,
                self.agreed_at.is_some(),
                enabled,
                self.stopped
            )),
            enabled,
            pending,
            incoming: pending && self.proposer != own,
            confirming: pending && self.agreed_at.is_some(),
            can_manage: true,
            ..Default::default()
        }
    }
}
fn view(round: Option<&Round>, own: &str) -> RecallPolicy {
    round.map(|r| r.view(own)).unwrap_or(RecallPolicy {
        can_manage: true,
        ..Default::default()
    })
}
impl RecallPolicy {
    fn allows_decision(&self, action: RecallDecision, last: Option<&Round>, own: &str) -> bool {
        match action {
            RecallDecision::Request => !self.enabled && !self.pending,
            RecallDecision::Accept => self.incoming && !self.confirming,
            RecallDecision::Decline => {
                self.incoming || (self.confirming && last.is_some_and(|r| r.proposer != own))
            }
            RecallDecision::Cancel => {
                self.pending && !self.incoming && last.is_some_and(|r| r.proposer == own)
            }
            RecallDecision::Stop => self.enabled,
            RecallDecision::Enable => false,
        }
    }
}

#[test]
fn accepting_a_recall_proposal_requires_a_fresh_incoming_request() {
    let mut round = Round {
        round: 1,
        proposal: [1; 16],
        proposer: "sender".into(),
        accepted: None,
        agreed_at: None,
        stopped: false,
    };
    let accepts = |round: &Round, own: &str| {
        round
            .view(own)
            .allows_decision(RecallDecision::Accept, Some(round), own)
    };
    assert!(accepts(&round, "recipient"));
    assert!(!accepts(&round, "sender"));
    round.agreed_at = Some(10);
    assert!(!accepts(&round, "recipient"));
}

// Monotone, commutative facts. A cancellation invalidates the entire proposal.
// A stop closes the previously established interval at its earliest signed end.
fn apply(c: &Connection, control: &Control) -> Result<bool, LogError> {
    let host = control.host();
    let key = host.as_bytes().as_slice();
    let action = control.action;
    let cancelled = matches!(action, RecallDecision::Decline | RecallDecision::Cancel);
    // The two accounts can have multiple proposals in flight on disconnected
    // devices. Stop closes the whole generation, including late sibling copies.
    // Cancellation is narrower and invalidates only the matching proposal.
    let mut closed = false;
    if action == RecallDecision::Stop {
        closed = c.execute(
            "INSERT INTO recall_stops VALUES(?1,?2,?3)
            ON CONFLICT(host,round) DO UPDATE SET wall=excluded.wall WHERE wall>excluded.wall",
            params![key, control.round, control.wall as i64],
        )? != 0;
        c.execute(
            "UPDATE recall_agreements SET stopped=?3
            WHERE host=?1 AND round<=?2 AND stopped IS NULL",
            params![key, control.round, control.wall as i64],
        )?;
        c.execute(
            "UPDATE recall_agreements SET stopped=?3
            WHERE host=?1 AND round<=?2 AND stopped>?3",
            params![key, control.round, control.wall as i64],
        )?;
    }
    let cutoff: Option<i64> = c
        .prepare_cached("SELECT min(wall) FROM recall_stops WHERE host=?1 AND round>=?2")?
        .query_row(params![key, control.round], |row| row.get(0))?;
    let stop = if cancelled {
        Some(control.wall as i64)
    } else {
        cutoff
    };
    let agreed_at = (action == RecallDecision::Accept).then_some(control.wall as i64);
    let confirmed = (action == RecallDecision::Enable).then_some(control.wall as i64);
    let changed = c.execute(
        "INSERT INTO recall_agreements VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
 ON CONFLICT(host,round,proposal,proposer) DO UPDATE SET
 requested=max(requested,excluded.requested),
 agreed_at=CASE WHEN agreed_at IS NULL OR excluded.agreed_at<agreed_at THEN excluded.agreed_at ELSE agreed_at END,
 confirmed=CASE WHEN confirmed IS NULL OR excluded.confirmed<confirmed THEN excluded.confirmed ELSE confirmed END,
 stopped=CASE WHEN stopped IS NULL OR excluded.stopped<stopped THEN excluded.stopped ELSE stopped END,
 cancelled=max(cancelled,excluded.cancelled)
 WHERE requested<excluded.requested OR cancelled<excluded.cancelled OR
 (excluded.agreed_at IS NOT NULL AND (agreed_at IS NULL OR agreed_at>excluded.agreed_at)) OR
 (excluded.confirmed IS NOT NULL AND (confirmed IS NULL OR confirmed>excluded.confirmed)) OR
 (excluded.stopped IS NOT NULL AND (stopped IS NULL OR stopped>excluded.stopped))",
        params![
            key, control.round, control.proposal.as_slice(), control.proposer,
            control.grant().as_slice(), action==RecallDecision::Request,
            agreed_at, confirmed, stop, cancelled
        ],
    )?;
    Ok(changed != 0 || closed)
}
fn link(
    c: &Connection,
    control: &Control,
    device: ConversationId,
    event: EventId,
) -> Result<(), LogError> {
    if control.action == RecallDecision::Enable {
        insert_link(c, control.host(), device, control.grant(), event)?;
    }
    Ok(())
}
fn insert_link(
    c: &Connection,
    host: ConversationId,
    device: ConversationId,
    grant: [u8; 16],
    event: EventId,
) -> Result<(), LogError> {
    c.execute(
        "INSERT OR IGNORE INTO recall_links VALUES(?1,?2,?3,?4)",
        params![
            host.as_bytes().as_slice(),
            device.as_bytes().as_slice(),
            grant.as_slice(),
            event.as_bytes().as_slice()
        ],
    )?;
    Ok(())
}
impl Node {
    pub fn dm_recall_policy(&self, peer: &str) -> Result<RecallPolicy, NodeError> {
        let own = self.account_id();
        let host = account_conversation_id(&own, peer);
        Ok(self.storage.database().read(|c| {
            let mut policy = view(current(c, host)?.as_ref(), &own);
            if policy.revision.is_some() {
                let mut stmt = c.prepare_cached(
                    "SELECT confirmed,stopped FROM recall_agreements
                     WHERE host=?1 AND requested=1 AND agreed_at IS NOT NULL AND confirmed>=agreed_at
                     AND cancelled=0 ORDER BY round DESC,proposal DESC,proposer DESC LIMIT 10",
                )?;
                let mut rows = stmt.query([host.as_bytes().as_slice()])?;
                while let Some(row) = rows.next()? {
                    if let Some(end) = row.get::<_, Option<i64>>(1)? {
                        policy.changes.push((end as u64, false));
                    }
                    policy.changes.push((row.get::<_, i64>(0)? as u64, true));
                }
            }
            Ok(policy)
        })?)
    }
    // The body can arrive after its control. Check known transcript headers
    // without opening bodies or taking the document/received-store locks.
    pub(in crate::node) fn permits_observed_recall(
        &self,
        peer: &str,
        target: EventId,
        wall: u64,
    ) -> Result<bool, LogError> {
        let host = account_conversation_id(&self.account_id(), peer);
        self.storage.database().read(|c| {
            let row = c
                .prepare_cached(
                    "SELECT clock,kind,deadline FROM transcript_rows
                WHERE conversation=?1 AND kind IN (1,2,3) AND logical_id=?2
                UNION ALL SELECT clock,kind,deadline FROM transcript_rows
                WHERE conversation=?1 AND kind IN (2,3) AND row_key=?2
                UNION ALL SELECT t.clock,t.kind,t.deadline FROM file_identity_aliases a
                    JOIN transcript_rows t ON t.kind=3 AND t.conversation=a.host AND t.row_key=a.manifest
                    WHERE a.host=?1 AND a.logical=?2 LIMIT 1",
                )?
                .query_row(
                    params![host.as_bytes().as_slice(), target.as_bytes().as_slice()],
                    |r| {
                        Ok((
                            u64::from_be_bytes(r.get(0)?),
                            r.get::<_, i64>(1)?,
                            r.get::<_, Option<[u8; 8]>>(2)?.map(u64::from_be_bytes),
                        ))
                    },
                )
                .optional()?;
            // A signed claim may arrive first. Retain it in the document store,
            // but wait for the authenticated original before applying a tombstone.
            let Some((sent, kind, deadline)) = row else {
                return Ok(false);
            };
            if wall < sent {
                return Ok(false);
            }
            if deadline.is_some_and(|end| wall >= end) {
                return Ok(false);
            }
            Ok(wall.saturating_sub(sent) <= super::RECALL_WINDOW_MS
                || eligible(c, host, target, true, kind == 3, sent)?)
        })
    }
    pub(in crate::node) fn import_recall_fact(&self, bytes: &[u8]) -> Result<(), NodeError> {
        let Some(fact) = Fact::decode(bytes, &self.account_id()) else {
            return Err(NodeError::RequestConflict);
        };
        let _guard = self.recall_policy_commit.lock().expect("recall policy");
        if self
            .storage
            .database()
            .transaction(|c| apply(c, &fact.control))?
        {
            self.note_ui_change();
        }
        Ok(())
    }
    fn save_fact(&self, fact: &Fact, bytes: &[u8]) -> Result<(), NodeError> {
        let meta = AccountDocumentMeta::new(
            &self.account,
            self.user_id(),
            fact.key(),
            MAX_CLOCK - fact.control.wall,
            bytes,
            false,
        );
        let changed = self
            .account_documents
            .lock()
            .expect("documents")
            .merge(meta, bytes)?;
        if changed {
            self.documents_changed_domain(Some(AccountDocumentDomain::RecallAgreement));
        }
        Ok(())
    }
    // Only the local account signs a decision. Queue before appending transport
    // events, so a partial fanout or crash cannot lose the local decision.
    fn publish_fact(
        &self,
        fact: &Fact,
        targets: &[crate::discovery::roster::PeerRecord],
    ) -> Result<Vec<(crate::discovery::roster::PeerRecord, ConversationId)>, NodeError> {
        let payload = serde_json::to_vec(fact).expect("recall fact");
        self.storage.database().transaction(|c| {
            apply(c, &fact.control)?;
            if targets.is_empty() {
                c.execute(
                    "INSERT OR IGNORE INTO recall_publications VALUES(?1,x'',?2,?3)",
                    params![
                        fact.id().as_slice(),
                        &payload,
                        fact.control.route.recipient_account
                    ],
                )?;
            }
            for target in targets {
                c.execute(
                    "INSERT OR IGNORE INTO recall_publications VALUES(?1,?2,?3,?4)",
                    params![
                        fact.id().as_slice(),
                        target.public.ed25519_pub.as_slice(),
                        &payload,
                        fact.control.route.recipient_account
                    ],
                )?;
            }
            Ok(())
        })?;
        self.recall_pending
            .store(true, std::sync::atomic::Ordering::Release);
        self.note_ui_change();
        self.save_fact(fact, &payload)?;
        let mut accepted = Vec::new();
        for target in targets {
            if let Ok(device) = self.publish_recall_copy(fact, &payload, &target.public) {
                accepted.push((target.clone(), device));
            }
        }
        self.refresh_recall_pending()?;
        Ok(accepted)
    }
    fn refresh_recall_pending(&self) -> Result<(), NodeError> {
        let pending = self.storage.database().read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM recall_publications)",
                [],
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        self.recall_pending
            .store(pending, std::sync::atomic::Ordering::Release);
        Ok(())
    }
    fn publish_recall_copy(
        &self,
        fact: &Fact,
        bytes: &[u8],
        target: &crate::identity::device::PublicIdentity,
    ) -> Result<ConversationId, NodeError> {
        let device =
            super::super::conversation::dm_conversation_id(&self.identity.public(), target);
        let mut wire = MAGIC.to_vec();
        wire.extend(bytes);
        let sealed =
            crate::dm::seal(&self.identity, &target.x25519_pub, &wire).map_err(NodeError::Seal)?;
        let (_, id) =
            self.append_event_with_profile_parent(device, EventKind::React, sealed, None)?;
        self.storage.database().transaction(|c| {
            link(c, &fact.control, device, id)?;
            c.execute(
                "DELETE FROM recall_publications WHERE fact=?1 AND device IN (?2,x'')",
                params![fact.id().as_slice(), target.ed25519_pub.as_slice()],
            )?;
            Ok(())
        })?;
        Ok(device)
    }
    pub(in crate::node) fn recover_recall_facts(&self) -> Result<(), NodeError> {
        let domain = AccountDocumentDomain::RecallAgreement;
        let mut after = None;
        let page = self.account_documents(domain, None, 64)?;
        let digest = page.digest;
        let ready = self.storage.database().read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM recall_projection WHERE id=1 AND digest=?1)",
                [digest.as_slice()],
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        if !ready {
            loop {
                let page = self.account_documents(domain, after.as_ref(), 64)?;
                for meta in page.items {
                    if let Some(doc) = self.account_document(&meta.key)? {
                        self.import_recall_fact(doc.payload())?;
                    }
                }
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
            self.storage.database().transaction(|c| {
                c.execute(
                    "INSERT OR REPLACE INTO recall_projection VALUES(1,?1)",
                    [digest.as_slice()],
                )?;
                Ok(())
            })?;
        }
        // Restore the account document even if a crash interrupted local fanout.
        let mut after = Vec::<u8>::new();
        loop {
            let pending = self.storage.database().read(|c| {
                let mut stmt = c.prepare(
                    "SELECT fact,payload FROM recall_publications
                     WHERE fact>?1 GROUP BY fact ORDER BY fact LIMIT 64",
                )?;
                let rows = stmt.query_map([&after], |r| {
                    Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })?;
            if pending.is_empty() {
                break;
            }
            for (id, bytes) in pending {
                after = id;
                if let Some(fact) = Fact::decode(&bytes, &self.account_id()) {
                    self.save_fact(&fact, &bytes)?;
                }
            }
        }
        self.resume_recall_confirmations()?;
        self.refresh_recall_pending()
    }
    // Startup and sibling sync must apply the entire set before signing.
    // A cancellation can follow acceptance on a later page.
    pub(in crate::node) fn resume_recall_confirmations(&self) -> Result<(), NodeError> {
        let own = self.account_id();
        let mut after = (Vec::<u8>::new(), Vec::<u8>::new());
        loop {
            let pending = self.storage.database().read(|c| {
                let mut stmt = c.prepare_cached(
                    "SELECT host,grant_id FROM recall_agreements
                    WHERE proposer=?1 AND requested=1 AND agreed_at IS NOT NULL AND confirmed IS NULL
                    AND stopped IS NULL AND (host,grant_id)>(?2,?3)
                    ORDER BY host,grant_id LIMIT 64",
                )?;
                let rows = stmt.query_map(params![own, after.0, after.1], |r| {
                    Ok((r.get::<_, [u8; 32]>(0)?, r.get::<_, [u8; 16]>(1)?))
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })?;
            if pending.is_empty() {
                break;
            }
            for (host, grant) in pending {
                after = (host.to_vec(), grant.to_vec());
                let id = Fact::decision_id(
                    grant,
                    self.account.public().ed25519_pub,
                    RecallDecision::Request,
                );
                let key = AccountDocumentKey::RecallAgreement {
                    fact: hex::encode(id),
                };
                if let Some(doc) = self.account_document(&key)?
                    && let Some(request) = Fact::decode(doc.payload(), &own)
                {
                    let _guard = self.recall_policy_commit.lock().expect("recall policy");
                    let last = self
                        .storage
                        .database()
                        .read(|c| current(c, ConversationId::new(host)))?;
                    self.confirm_if_ready(&request.control, last)?;
                }
            }
        }
        Ok(())
    }
    pub(in crate::node) fn retry_recall_publications(
        &self,
        peer: &crate::discovery::Announce,
    ) -> Result<(), NodeError> {
        let Some(account) = peer.account_id() else {
            return Ok(());
        };
        let _guard = self.recall_policy_commit.lock().expect("recall policy");
        let pending = self.storage.database().read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT payload FROM recall_publications
                WHERE recipient=?1 AND device IN (?2,x'') LIMIT 16",
            )?;
            let rows = stmt.query_map(params![account, peer.ed25519_pub.as_slice()], |r| {
                r.get::<_, Vec<u8>>(0)
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        for bytes in pending {
            if let Some(fact) = Fact::decode(&bytes, &self.account_id())
                && fact.control.route.recipient_account == account
                && fact.control.route.sender_account == self.account_id()
            {
                self.save_fact(&fact, &bytes)?;
                self.publish_recall_copy(&fact, &bytes, &peer.public())?;
            }
        }
        self.refresh_recall_pending()
    }
    pub(in crate::node) fn receive_recall_policy(
        &self,
        actor: &str,
        bytes: &[u8],
        device: ConversationId,
        event: EventId,
    ) -> Result<bool, NodeError> {
        if let Some(raw) = bytes.strip_prefix(FILE_LINK) {
            // The outer event and its account certificate have already been checked.
            if let Ok(grant) = <[u8; 16]>::try_from(raw) {
                let host = account_conversation_id(&self.account_id(), actor);
                self.storage
                    .database()
                    .transaction(|c| insert_link(c, host, device, grant, event))?;
            }
            return Ok(true);
        }
        let Some(body) = bytes.strip_prefix(MAGIC) else {
            return Ok(bytes.starts_with(b"MTRP1"));
        };
        let own = self.account_id();
        let Some(fact) = Fact::decode(body, &own) else {
            return Ok(true);
        };
        let control = &fact.control;
        if actor != control.route.sender_account || control.route.recipient_account != own {
            return Ok(true);
        }
        let _guard = self.recall_policy_commit.lock().expect("recall policy");
        self.save_fact(&fact, body)?;
        let last = self.storage.database().transaction(|c| {
            apply(c, control)?;
            link(c, control, device, event)?;
            current(c, control.host())
        })?;
        self.note_ui_change();
        self.confirm_if_ready(control, last)?;
        Ok(true)
    }
    // Called under recall_policy_commit. A signed acceptance may arrive on
    // a different device before the original account request is replicated.
    fn confirm_if_ready(&self, control: &Control, last: Option<Round>) -> Result<(), NodeError> {
        let own = self.account_id();
        if matches!(
            control.action,
            RecallDecision::Request | RecallDecision::Accept
        ) && let Some(r) = last
            && let Some(agreed_at) = r.agreed_at
            && !r.stopped
            && r.accepted.is_none()
            && r.round == control.round
            && r.proposal == control.proposal
            && r.proposer == own
            && control.proposer == own
        {
            let peer = if control.route.sender_account == own {
                &control.route.recipient_account
            } else {
                &control.route.sender_account
            };
            let confirm = Control {
                route: DmRoute {
                    sender_account: own,
                    recipient_account: peer.clone(),
                },
                action: RecallDecision::Enable,
                wall: super::super::node::now_millis().max(agreed_at),
                ..control.clone()
            };
            self.publish_fact(&Fact::new(self, confirm), &self.recall_targets(peer))?;
        }
        Ok(())
    }
    fn recall_targets(&self, peer: &str) -> Vec<crate::discovery::roster::PeerRecord> {
        self.account_fanout_targets(peer)
            .into_iter()
            .filter(|p| p.account_id.as_deref() == Some(peer))
            .collect()
    }
    pub async fn set_dm_recall_policy_if(
        self: &std::sync::Arc<Self>,
        peer: &str,
        action: RecallDecision,
        expected: Option<&str>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        let own = self.account_id();
        let host = account_conversation_id(&own, peer);
        let targets = self.recall_targets(peer);
        let mut accepted = Vec::new();
        super::super::message_actions::commit_control_if(authorize, || {
            let _guard = self.recall_policy_commit.lock().expect("recall policy");
            let last = self.storage.database().read(|c| current(c, host))?;
            let state = view(last.as_ref(), &own);
            let allowed = state.allows_decision(action, last.as_ref(), &own);
            if !allowed || state.revision.as_deref() != expected {
                return Err(NodeError::RequestConflict);
            }
            let random = super::super::node::random_msg_id();
            let (round, proposal, proposer) = match (&last, action) {
                (_, RecallDecision::Request) => (
                    last.as_ref().map_or(1, |r| r.round.saturating_add(1)),
                    random[..16].try_into().unwrap(),
                    own.clone(),
                ),
                (Some(r), _) => (r.round, r.proposal, r.proposer.clone()),
                _ => return Err(NodeError::RequestConflict),
            };
            let control = Control {
                route: DmRoute {
                    sender_account: own.clone(),
                    recipient_account: peer.into(),
                },
                round,
                proposal,
                proposer,
                action,
                wall: super::super::node::now_millis(),
            };
            if !control.valid(&own, &own) {
                return Err(NodeError::InvalidInput("invalid recall agreement".into()));
            }
            if targets.is_empty()
                && !matches!(
                    action,
                    RecallDecision::Stop | RecallDecision::Cancel | RecallDecision::Decline
                )
            {
                return Err(NodeError::UnknownPeer(peer.to_owned()));
            }
            accepted = self.publish_fact(&Fact::new(self, control), &targets)?;
            Ok(())
        })?;
        // A second, bounded bidirectional exchange retrieves the proposer's
        // countersignature. Offline acceptance stays pending until reconciliation.
        if action == RecallDecision::Accept {
            self.sync_published_device_events(accepted.clone()).await;
        }
        self.sync_published_device_events(accepted).await;
        Ok(())
    }
    pub(in crate::node) fn dm_message_id(&self, peer: &str) -> Result<[u8; 32], LogError> {
        let host = account_conversation_id(&self.account_id(), peer);
        let grant = self
            .storage
            .database()
            .read(|c| current(c, host))?
            .filter(|round| !round.stopped)
            .and_then(|round| round.accepted);
        Ok(super::super::delivery_receipt::new_text_id(grant))
    }
    // A linked device may know the account grant without having a local
    // confirmation event. Add one encrypted reference before taking delivery.
    pub(in crate::node) fn ensure_manifest_recall_links(
        &self,
        peer: Option<&str>,
        targets: &[crate::discovery::PeerRecord],
    ) -> Result<(), NodeError> {
        let Some(peer) = peer else { return Ok(()) };
        let host = account_conversation_id(&self.account_id(), peer);
        let Some(grant) = self
            .storage
            .database()
            .read(|c| current(c, host))?
            .filter(|r| !r.stopped)
            .and_then(|r| r.accepted)
        else {
            return Ok(());
        };
        let own = self.identity.public();
        for target in targets {
            let device = super::super::conversation::dm_conversation_id(&own, &target.public);
            if self.manifest_recall_parent(peer, device)?.is_some() {
                continue;
            }
            let wire = [FILE_LINK, grant.as_slice()].concat();
            let sealed = crate::dm::seal(&self.identity, &target.public.x25519_pub, &wire)
                .map_err(NodeError::Seal)?;
            let (_, id) =
                self.append_event_with_profile_parent(device, EventKind::React, sealed, None)?;
            self.storage
                .database()
                .transaction(|c| insert_link(c, host, device, grant, id))?;
        }
        Ok(())
    }
    pub(in crate::node) fn manifest_recall_parent(
        &self,
        peer: &str,
        device: ConversationId,
    ) -> Result<Option<EventId>, LogError> {
        let host = account_conversation_id(&self.account_id(), peer);
        self.storage.database().read(|c| {
            let Some(grant) = current(c, host)?
                .filter(|r| !r.stopped)
                .and_then(|r| r.accepted)
            else {
                return Ok(None);
            };
            Ok(c.query_row(
                "SELECT event FROM recall_links WHERE host=?1 AND device=?2 AND grant_id=?3",
                params![
                    host.as_bytes().as_slice(),
                    device.as_bytes().as_slice(),
                    grant.as_slice()
                ],
                |r| r.get(0).map(EventId::new),
            )
            .optional()?)
        })
    }
    pub(in crate::node) fn group_recall_parent(
        &self,
        group: ConversationId,
    ) -> Result<Option<EventId>, LogError> {
        self.storage.database().read(|c| {
            let rule = c
                .query_row(
                    "SELECT r.event,r.enabled FROM group_metadata_index m
                JOIN group_recall_rules r ON r.job=m.job
                WHERE m.channel=?1 ORDER BY r.rank DESC LIMIT 1",
                    [group.as_bytes().as_slice()],
                    |r| Ok((EventId::new(r.get(0)?), r.get::<_, bool>(1)?)),
                )
                .optional()?;
            Ok(rule.filter(|(_, on)| *on).map(|(id, _)| id))
        })
    }
    pub(in crate::node) fn group_message_rule(
        &self,
        host: ConversationId,
        target: EventId,
    ) -> Result<Option<EventId>, LogError> {
        if !self.recall_index_ready(host)? {
            return Err(LogError::StaleCursor);
        }
        self.storage
            .database()
            .read(|c| group_rule(c, host, target))
    }
    pub(in crate::node) fn unlimited_recall(
        &self,
        host: ConversationId,
        target: EventId,
        dm: bool,
        file: bool,
        sent: u64,
    ) -> Result<bool, LogError> {
        self.storage
            .database()
            .read(|c| eligible(c, host, target, dm, file, sent))
    }
    pub(in crate::node) fn recall_target_expired(
        &self,
        host: ConversationId,
        target: EventId,
        at: u64,
    ) -> Result<bool, LogError> {
        self.storage.database().read(|c| {
            Ok(c.prepare_cached(
                "SELECT EXISTS(
                SELECT 1 FROM transcript_rows WHERE conversation=?1
                    AND kind IN(1,2,3) AND logical_id=?2 AND deadline<=?3
                UNION ALL SELECT 1 FROM transcript_rows WHERE conversation=?1
                    AND kind IN(1,2,3) AND row_key=?2 AND deadline<=?3
                UNION ALL SELECT 1 FROM file_identity_aliases a
                    JOIN transcript_rows t ON t.kind=3 AND t.conversation=a.host AND t.row_key=a.manifest
                    WHERE a.host=?1 AND a.logical=?2 AND t.deadline<=?3)",
            )?
            .query_row(
                params![
                    host.as_bytes().as_slice(),
                    target.as_bytes().as_slice(),
                    at.to_be_bytes().as_slice()
                ],
                |r| r.get(0),
            )?)
        })
    }
    pub(in crate::node) fn mark_recall_policy(
        &self,
        host: ConversationId,
        dm: bool,
        rows: &mut [super::super::HistoryEntry],
    ) -> Result<(), LogError> {
        if rows.is_empty() {
            return Ok(());
        }
        self.storage.database().read(|c| {
            let table = if dm {
                "SELECT EXISTS(SELECT 1 FROM recall_agreements WHERE host=?1)"
            } else {
                "SELECT EXISTS(SELECT 1 FROM group_metadata_index m
                    JOIN group_recall_rules r ON r.job=m.job WHERE m.channel=?1)"
            };
            if !c
                .prepare_cached(table)?
                .query_row([host.as_bytes().as_slice()], |r| r.get::<_, bool>(0))?
            {
                return Ok(());
            }
            // One bounded query per page fragment, independent of retained history size.
            for page in rows.chunks_mut(64) {
                use rusqlite::types::Value;
                let mut args = vec![
                    Value::Blob(host.as_bytes().to_vec()),
                    Value::Blob(b"MeshPartEventsV1".to_vec()),
                ];
                let mut sql = String::from(
                    "WITH bindings AS (SELECT ?1,?2), page(i,id,sent,file) AS (VALUES ",
                );
                for (i, row) in page.iter().enumerate() {
                    if i > 0 {
                        sql.push(',');
                    }
                    sql.push_str(&format!("({i},?,?,?)"));
                    args.extend([
                        Value::Blob(row.id.as_bytes().to_vec()),
                        Value::Integer(row.wall_clock.min(i64::MAX as u64) as i64),
                        Value::Integer(i64::from(row.file.is_some())),
                    ]);
                }
                sql.push_str(") SELECT i FROM page WHERE ");
                sql.push_str(if dm { DM_ELIGIBLE } else { GROUP_ELIGIBLE });
                let mut stmt = c.prepare_cached(&sql)?;
                let mut ids = stmt.query(rusqlite::params_from_iter(args))?;
                while let Some(row) = ids.next()? {
                    page[row.get::<_, u16>(0)? as usize].unlimited_recall = true;
                }
            }
            Ok(())
        })
    }
}
// A grant identifies one account pair and proposal. A matching ID alone never
// authorizes a later message. Signed cancellation voids even a delayed confirm.
const DM_ELIGIBLE: &str = "EXISTS(
    SELECT 1 FROM recall_agreements r
    WHERE r.host=?1 AND r.requested=1 AND r.agreed_at IS NOT NULL AND r.confirmed>=r.agreed_at AND r.cancelled=0
    AND r.confirmed<=page.sent AND (r.stopped IS NULL OR page.sent<r.stopped)
    AND r.grant_id=CASE WHEN page.file=0 THEN substr(page.id,1,16)
        ELSE (SELECT d.grant_id FROM retained_event_parents p
            JOIN retained_events e ON e.domain=p.domain AND e.id=p.child
            JOIN recall_links d ON d.host=?1 AND d.device=e.conversation AND d.event=p.parent
            WHERE p.domain=?2 AND p.child IN (
                SELECT page.id UNION ALL SELECT manifest FROM file_identity_aliases
                WHERE host=?1 AND logical=page.id
            ) LIMIT 1) END)";
const GROUP_ELIGIBLE: &str = "EXISTS(
    SELECT 1 FROM group_metadata_index m
    JOIN channel_event_authority a ON a.job=m.source_job AND a.channel=m.channel AND a.event=page.id
    JOIN group_recall_rules r ON r.job=m.job AND r.rank=(SELECT max(rank) FROM group_recall_rules WHERE job=m.job AND rank<a.rank)
    JOIN retained_event_parents p ON p.domain=?2 AND p.child=a.event AND p.parent=r.event
    WHERE m.channel=?1 AND r.enabled=1)";
fn eligible(
    c: &Connection,
    host: ConversationId,
    target: EventId,
    dm: bool,
    file: bool,
    sent: u64,
) -> Result<bool, LogError> {
    if !dm {
        return Ok(group_rule(c, host, target)?.is_some());
    }
    let sql =
        format!("WITH page(id,sent,file) AS (VALUES(?3,?4,?5)) SELECT {DM_ELIGIBLE} FROM page");
    Ok(c.prepare_cached(&sql)?.query_row(
        params![
            host.as_bytes().as_slice(),
            b"MeshPartEventsV1".as_slice(),
            target.as_bytes().as_slice(),
            sent.min(i64::MAX as u64) as i64,
            file
        ],
        |r| r.get(0),
    )?)
}
fn group_rule(
    c: &Connection,
    host: ConversationId,
    target: EventId,
) -> Result<Option<EventId>, LogError> {
    let sql="SELECT r.event FROM group_metadata_index m JOIN channel_event_authority a ON a.job=m.source_job AND a.channel=m.channel AND a.event=?2
         JOIN group_recall_rules r ON r.job=m.job AND r.rank=(SELECT max(rank) FROM group_recall_rules WHERE job=m.job AND rank<a.rank)
         JOIN retained_event_parents p ON p.domain=?3 AND p.child=a.event AND p.parent=r.event
         WHERE m.channel=?1 AND r.enabled=1";
    Ok(c.prepare_cached(sql)?
        .query_row(
            params![
                host.as_bytes().as_slice(),
                target.as_bytes().as_slice(),
                b"MeshPartEventsV1".as_slice()
            ],
            |r| r.get(0).map(EventId::new),
        )
        .optional()?)
}

#[cfg(test)]
mod tests;
