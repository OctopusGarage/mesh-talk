//! Account-scoped consent and signed group policy references. A change never
//! updates transcript rows. Only a verified peer control or local admission
//! can contribute one side of a private agreement.
use super::super::{DmRoute, Node, NodeError, conversation::account_conversation_id};
use crate::eventlog::{ConversationId, EventId, EventKind, LogError};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAGIC: &[u8] = b"MTRP1";
const SCHEMA:&str="
CREATE TABLE dm_recall_rounds(host BLOB NOT NULL, round INTEGER NOT NULL, proposal BLOB NOT NULL, proposer TEXT NOT NULL, requested INTEGER NOT NULL DEFAULT 0, accepted BLOB, stopped INTEGER NOT NULL DEFAULT 0, accepted_at BLOB, stopped_at BLOB, PRIMARY KEY(host,round,proposal,proposer)) WITHOUT ROWID;
CREATE INDEX dm_recall_current ON dm_recall_rounds(host,round,proposal,proposer) WHERE requested=1;
CREATE INDEX dm_recall_history ON dm_recall_rounds(host,round,proposal,proposer) WHERE requested=1 AND accepted IS NOT NULL;
CREATE UNIQUE INDEX dm_recall_grants ON dm_recall_rounds(host,accepted) WHERE accepted IS NOT NULL;
CREATE TABLE dm_recall_parents(host BLOB NOT NULL,device BLOB NOT NULL,grant_id BLOB NOT NULL,event BLOB NOT NULL,PRIMARY KEY(host,device,grant_id)) WITHOUT ROWID;
CREATE INDEX dm_recall_parent_event ON dm_recall_parents(host,event);
";
pub(super) fn initialize(c: &Connection) -> Result<(), LogError> {
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='dm_recall_rounds')",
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
    answer: [u8; 16],
}
impl Control {
    fn grant(&self) -> [u8; 16] {
        let mut hash = Sha256::new();
        hash.update(MAGIC);
        hash.update(self.proposer.as_bytes());
        hash.update(self.round.to_be_bytes());
        hash.update(self.proposal);
        hash.update(self.answer);
        hash.finalize()[..16].try_into().expect("digest prefix")
    }
    fn valid(&self, actor: &str, own: &str) -> bool {
        let a = &self.route.sender_account;
        let b = &self.route.recipient_account;
        a == actor
            && a != b
            && (a == own || b == own)
            && self.round > 0
            && self.round < i64::MAX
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
                RecallDecision::Enable => false,
            }
    }
    fn host(&self) -> ConversationId {
        account_conversation_id(&self.route.sender_account, &self.route.recipient_account)
    }
}
struct Round {
    round: i64,
    proposal: [u8; 16],
    proposer: String,
    accepted: Option<[u8; 16]>,
    stopped: bool,
}
fn current(c: &Connection, host: ConversationId) -> Result<Option<Round>, LogError> {
    Ok(c.query_row("SELECT round,proposal,proposer,accepted,stopped FROM dm_recall_rounds WHERE host=?1 AND requested=1 ORDER BY round DESC,proposal DESC,proposer DESC LIMIT 1",[host.as_bytes().as_slice()],|r|Ok(Round{round:r.get(0)?,proposal:r.get(1)?,proposer:r.get(2)?,accepted:r.get(3)?,stopped:r.get(4)?})).optional()?)
}
impl Round {
    fn view(&self, own: &str) -> RecallPolicy {
        let enabled = self.accepted.is_some() && !self.stopped;
        let pending = !self.stopped && self.accepted.is_none();
        RecallPolicy {
            revision: Some(format!(
                "{}:{}:{}:{}:{}",
                self.round,
                hex::encode(self.proposal),
                self.proposer,
                enabled,
                self.stopped
            )),
            enabled,
            pending,
            incoming: pending && self.proposer != own,
            can_manage: true,
            loading: false,
            changes: Vec::new(),
        }
    }
}
fn view(round: Option<&Round>, own: &str) -> RecallPolicy {
    round.map(|r| r.view(own)).unwrap_or(RecallPolicy {
        can_manage: true,
        ..Default::default()
    })
}
fn apply(
    c: &Connection,
    control: &Control,
    device: ConversationId,
    event: EventId,
    wall: u64,
) -> Result<bool, LogError> {
    let host = control.host();
    let key = host.as_bytes().as_slice();
    let grant = (control.action == RecallDecision::Accept).then(|| control.grant());
    let requested = control.action == RecallDecision::Request;
    let stopped = matches!(
        control.action,
        RecallDecision::Stop | RecallDecision::Decline | RecallDecision::Cancel
    );
    let changed=c.execute("INSERT INTO dm_recall_rounds VALUES(?1,?2,?3,?4,?5,?6,?7,CASE WHEN ?6 IS NOT NULL THEN ?8 END,CASE WHEN ?7 THEN ?8 END)
        ON CONFLICT(host,round,proposal,proposer) DO UPDATE SET
        accepted_at=coalesce(accepted_at,excluded.accepted_at),stopped_at=coalesce(stopped_at,excluded.stopped_at),requested=max(requested,excluded.requested),accepted=coalesce(accepted,excluded.accepted),stopped=max(stopped,excluded.stopped)
        WHERE requested<excluded.requested OR (accepted IS NULL AND excluded.accepted IS NOT NULL) OR stopped<excluded.stopped",
        params![key,control.round,control.proposal.as_slice(),control.proposer,requested,grant.as_ref().map(|v|v.as_slice()),stopped,wall.to_be_bytes().as_slice()])?;
    if let Some(grant) = grant {
        c.execute(
            "INSERT OR IGNORE INTO dm_recall_parents VALUES(?1,?2,?3,?4)",
            params![
                key,
                device.as_bytes().as_slice(),
                grant.as_slice(),
                event.as_bytes().as_slice()
            ],
        )?;
    }
    Ok(changed != 0)
}
impl Node {
    pub fn dm_recall_policy(&self, peer: &str) -> Result<RecallPolicy, NodeError> {
        let own = self.account_id();
        let host = account_conversation_id(&own, peer);
        Ok(self.storage.database().read(|c|{
            let mut policy=view(current(c,host)?.as_ref(),&own);
            if policy.revision.is_some(){
                let mut stmt=c.prepare_cached("SELECT accepted_at,stopped_at FROM dm_recall_rounds WHERE host=?1 AND requested=1 AND accepted IS NOT NULL ORDER BY round DESC,proposal DESC,proposer DESC LIMIT 10")?;
                let mut rows=stmt.query([host.as_bytes().as_slice()])?;
                while let Some(row)=rows.next()?{
                    if let Some(end)=row.get::<_,Option<[u8;8]>>(1)? {policy.changes.push((u64::from_be_bytes(end),false));}
                    policy.changes.push((u64::from_be_bytes(row.get(0)?),true));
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
        self.storage.database().read(|c|{
            let row=c.prepare_cached("SELECT clock,kind FROM transcript_rows WHERE conversation=?1 AND kind IN (2,3) AND logical_id=?2
                UNION ALL SELECT clock,kind FROM transcript_rows WHERE conversation=?1 AND kind IN (2,3) AND row_key=?2 LIMIT 1")?
                .query_row(params![host.as_bytes().as_slice(),target.as_bytes().as_slice()],|r|Ok((u64::from_be_bytes(r.get(0)?),r.get::<_,i64>(1)?))).optional()?;
            let Some((sent,kind))=row else{return Ok(true)};
            Ok(wall.saturating_sub(sent)<=super::RECALL_WINDOW_MS || eligible(c,host,target,true,kind==3)?)
        })
    }
    pub(in crate::node) fn receive_recall_policy(
        &self,
        actor: &str,
        bytes: &[u8],
        device: ConversationId,
        event: EventId,
        wall: u64,
    ) -> Result<bool, NodeError> {
        let Some(body) = bytes.strip_prefix(MAGIC) else {
            return Ok(false);
        };
        if body.len() <= 1024
            && let Ok(control) = serde_json::from_slice::<Control>(body)
            && control.valid(actor, &self.account_id())
        {
            let _guard = self.recall_policy_commit.lock().expect("recall policy");
            if self
                .storage
                .database()
                .transaction(|c| apply(c, &control, device, event, wall))?
            {
                self.note_ui_change();
            }
        }
        Ok(true)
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
        let targets = self.account_fanout_targets(peer);
        let mut accepted = Vec::new();
        super::super::message_actions::commit_control_if(authorize, || {
            let _guard = self.recall_policy_commit.lock().expect("recall policy");
            let last = self.storage.database().read(|c| current(c, host))?;
            let state = view(last.as_ref(), &own);
            let allowed = match action {
                RecallDecision::Request => !state.enabled && !state.pending,
                RecallDecision::Accept | RecallDecision::Decline => state.incoming,
                RecallDecision::Cancel => state.pending && !state.incoming,
                RecallDecision::Stop => state.enabled,
                RecallDecision::Enable => false,
            };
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
                answer: random[16..].try_into().unwrap(),
            };
            if !control.valid(&own, &own) {
                return Err(NodeError::InvalidInput("invalid recall agreement".into()));
            }
            let mut bytes = MAGIC.to_vec();
            bytes.extend(
                serde_json::to_vec(&control).map_err(|e| NodeError::InvalidInput(e.to_string()))?,
            );
            let mut failure = None;
            // Publish to a real counterpart before accepting a local transition.
            for target in targets
                .iter()
                .filter(|p| p.account_id.as_deref() == Some(peer))
                .chain(
                    targets
                        .iter()
                        .filter(|p| p.account_id.as_deref() != Some(peer)),
                )
            {
                if accepted.is_empty() && target.account_id.as_deref() != Some(peer) {
                    break;
                }
                let device = super::super::conversation::dm_conversation_id(
                    &self.identity.public(),
                    &target.public,
                );
                let result = crate::dm::seal(&self.identity, &target.public.x25519_pub, &bytes)
                    .map_err(NodeError::Seal)
                    .and_then(|sealed| {
                        self.append_event_with_profile_parent(
                            device,
                            EventKind::React,
                            sealed,
                            None,
                        )
                    });
                match result {
                    Ok((_, id)) => {
                        // Each successful publication is durable, even if a later
                        // device fails. The allocation result is a sequence number.
                        let wall = super::super::node::now_millis();
                        self.storage
                            .database()
                            .transaction(|c| apply(c, &control, device, id, wall))?;
                        accepted.push((target.clone(), device));
                    }
                    Err(error) => failure = Some(error),
                }
            }
            if accepted.is_empty() {
                return Err(failure.unwrap_or_else(|| NodeError::UnknownPeer(peer.to_owned())));
            }
            self.note_ui_change();
            Ok(())
        })?;
        self.sync_published_device_events(accepted).await;
        Ok(())
    }
    pub(in crate::node) fn dm_message_id(&self, peer: &str) -> Result<[u8; 32], LogError> {
        let mut id = super::super::node::random_msg_id();
        let host = account_conversation_id(&self.account_id(), peer);
        if let Some(round) = self.storage.database().read(|c| current(c, host))?
            && !round.stopped
            && let Some(grant) = round.accepted
        {
            id[..16].copy_from_slice(&grant);
        }
        Ok(id)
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
                "SELECT event FROM dm_recall_parents WHERE host=?1 AND device=?2 AND grant_id=?3",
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
        self.storage.database().read(|c|{
            let rule=c.query_row("SELECT r.event,r.enabled FROM group_metadata_index m JOIN group_recall_rules r ON r.job=m.job WHERE m.channel=?1 ORDER BY r.rank DESC LIMIT 1",[group.as_bytes().as_slice()],|r|Ok((EventId::new(r.get(0)?),r.get::<_,bool>(1)?))).optional()?;
            Ok(rule.filter(|(_,on)|*on).map(|(id,_)|id))
        })
    }
    pub(in crate::node) fn group_message_rule(
        &self,
        host: ConversationId,
        target: EventId,
    ) -> Result<Option<EventId>, LogError> {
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
    ) -> Result<bool, LogError> {
        self.storage
            .database()
            .read(|c| eligible(c, host, target, dm, file))
    }
    pub(in crate::node) fn mark_recall_policy(
        &self,
        host: ConversationId,
        dm: bool,
        rows: &mut [super::super::HistoryEntry],
    ) -> Result<(), LogError> {
        self.storage.database().read(|c|{
            let table=if dm {"SELECT EXISTS(SELECT 1 FROM dm_recall_rounds WHERE host=?1)"}else{"SELECT EXISTS(SELECT 1 FROM group_metadata_index m JOIN group_recall_rules r ON r.job=m.job WHERE m.channel=?1)"};
            if c.query_row(table,[host.as_bytes().as_slice()],|r|r.get::<_,bool>(0))? {
                for row in rows {row.unlimited_recall=eligible(c,host,row.id,dm,row.file.is_some())?;}
            }
            Ok(())
        })
    }
}
fn eligible(
    c: &Connection,
    host: ConversationId,
    target: EventId,
    dm: bool,
    file: bool,
) -> Result<bool, LogError> {
    let key = host.as_bytes().as_slice();
    let id = target.as_bytes().as_slice();
    if dm && !file {
        return Ok(c.prepare_cached("SELECT EXISTS(SELECT 1 FROM dm_recall_rounds WHERE host=?1 AND accepted=?2 AND requested=1)")?.query_row(params![key,&id[..16]],|r|r.get(0))?);
    }
    if dm {
        let sql = "SELECT EXISTS(SELECT 1 FROM retained_event_parents p JOIN dm_recall_parents d ON d.host=?1 AND d.event=p.parent JOIN dm_recall_rounds r ON r.host=d.host AND r.accepted=d.grant_id WHERE p.domain=?3 AND p.child=?2 AND r.requested=1)";
        return Ok(c
            .prepare_cached(sql)?
            .query_row(params![key, id, b"MeshPartEventsV1".as_slice()], |r| {
                r.get(0)
            })?);
    }
    Ok(group_rule(c, host, target)?.is_some())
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
mod tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
    };
    #[test]
    fn stopped_round_is_terminal_even_when_events_arrive_out_of_order() {
        let connection = Connection::open_in_memory().unwrap();
        initialize(&connection).unwrap();
        let a = "a".repeat(32);
        let b = "b".repeat(32);
        let mut control = Control {
            route: DmRoute {
                sender_account: a.clone(),
                recipient_account: b.clone(),
            },
            round: 1,
            proposal: [1; 16],
            proposer: a.clone(),
            action: RecallDecision::Cancel,
            answer: [2; 16],
        };
        let host = control.host();
        let event = EventId::new([3; 32]);
        assert!(control.valid(&a, &b));
        assert!(!control.valid(&b, &a));
        assert!(apply(&connection, &control, host, event, 3000).unwrap());
        control.action = RecallDecision::Request;
        assert!(apply(&connection, &control, host, event, 1000).unwrap());
        assert!(!apply(&connection, &control, host, event, 1000).unwrap());
        control.action = RecallDecision::Accept;
        assert!(!control.valid(&a, &b));
        control.route = DmRoute {
            sender_account: b.clone(),
            recipient_account: a.clone(),
        };
        assert!(control.valid(&b, &a));
        apply(&connection, &control, host, event, 2000).unwrap();
        let policy = current(&connection, host).unwrap().unwrap().view(&a);
        assert!(!policy.enabled && !policy.pending);
    }
    #[tokio::test]
    async fn private_agreement_needs_peer_and_does_not_retroactively_change_messages() {
        let dir = tempfile::tempdir().unwrap();
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let alice = Account::generate();
        let bob = Account::generate();
        let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let pa = Announce::new_with_account(&a, &alice, "a", la.local_addr().unwrap().port());
        let pb = Announce::new_with_account(&b, &bob, "b", lb.local_addr().unwrap().port());
        let (mut a, _, _) =
            crate::node::test_support::node_with_files(&dir.path().join("a"), a, alice, &pb);
        std::sync::Arc::get_mut(&mut a).unwrap().expiry_clock_start = (
            std::time::Instant::now(),
            crate::node::node::now_millis() + 180_000,
        );
        let (b, _, _) =
            crate::node::test_support::node_with_files(&dir.path().join("b"), b, bob, &pa);
        for (n, path, p) in [(&a, "a", &pa), (&b, "b", &pb)] {
            n.configure_privacy(
                &dir.path().join(path),
                "pw",
                p,
                std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
            )
            .unwrap();
        }
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(a.clone().run_accept_loop(la));
        tasks.spawn(b.clone().run_accept_loop(lb));
        let peer = b.account_id();
        let before = a.enqueue_to_account(&peer, b"before", None).await.unwrap();
        a.flush_delivery(before).await;
        a.set_dm_recall_policy_if(&peer, RecallDecision::Request, None, |commit| commit())
            .await
            .unwrap();
        let offer = a.dm_recall_policy(&peer).unwrap();
        assert!(offer.pending && !offer.incoming);
        assert!(
            a.set_dm_recall_policy_if(
                &peer,
                RecallDecision::Accept,
                offer.revision.as_deref(),
                |commit| commit()
            )
            .await
            .is_err()
        );
        let remote = b.dm_recall_policy(&a.account_id()).unwrap();
        assert!(remote.incoming);
        b.set_dm_recall_policy_if(
            &a.account_id(),
            RecallDecision::Accept,
            remote.revision.as_deref(),
            |commit| commit(),
        )
        .await
        .unwrap();
        let active = a.dm_recall_policy(&peer).unwrap();
        assert!(active.enabled);
        let during = a.enqueue_to_account(&peer, b"during", None).await.unwrap();
        a.flush_delivery(during).await;
        a.set_dm_recall_policy_if(
            &peer,
            RecallDecision::Stop,
            active.revision.as_deref(),
            |commit| commit(),
        )
        .await
        .unwrap();
        let after = a.enqueue_to_account(&peer, b"after", None).await.unwrap();
        a.flush_delivery(after).await;
        for (node, other) in [(&a, &b), (&b, &a)] {
            let policy = node.dm_recall_policy(&other.account_id()).unwrap();
            assert!(!policy.enabled);
            assert_eq!(
                policy
                    .changes
                    .iter()
                    .map(|entry| entry.1)
                    .collect::<Vec<_>>(),
                [false, true]
            );
            let rows = node.account_history(&other.account_id(), 10).unwrap();
            assert_eq!(
                rows.iter().map(|r| r.unlimited_recall).collect::<Vec<_>>(),
                [false, true, false]
            );
        }
        let rows = a.account_history(&peer, 10).unwrap();
        assert!(a.recall_account(&peer, rows[0].id).await.is_err());
        assert!(a.recall_account(&peer, rows[2].id).await.is_err());
        assert!(
            !b.permits_observed_recall(&a.account_id(), rows[0].id, rows[0].wall_clock + 180_000)
                .unwrap()
        );
        assert!(
            b.permits_observed_recall(&a.account_id(), rows[1].id, rows[1].wall_clock + 180_000)
                .unwrap()
        );
        a.recall_account(&peer, rows[1].id).await.unwrap();
        assert!(a.account_history(&peer, 10).unwrap()[1].recalled);
    }
}
