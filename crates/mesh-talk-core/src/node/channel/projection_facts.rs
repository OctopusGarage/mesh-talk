//! Indexed per-event channel authority and bounded resumable reducer state.
use super::super::channel_account_authority::{AuthorityHistory, AuthoritySnapshot};
pub(crate) const LOAD_PROJECTION_SQL: &str = "SELECT next_rank,state,context FROM channel_projection_work WHERE job=CAST(?1 AS BLOB) AND channel=CAST(?2 AS BLOB)";
use super::{graph::AuthorityGraph, projection::MembershipReducer, *};
use crate::{
    eventlog::{LogError, repository::EventHeader},
    storage::profile::context::ProfileStorage,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::Arc;

const DOMAIN: &[u8; 16] = b"MeshPartEventsV1";

// Index by the caller's slot so repeated IDs and unreachable gaps keep their
// exact positions. Only this job's positive facts may populate the result.
const AUTHORIZED_RUN_SQL: &str = "WITH input(slot,event) AS (VALUES
    (0,?3),(1,?4),(2,?5),(3,?6),(4,?7),(5,?8),(6,?9),(7,?10),
    (8,?11),(9,?12),(10,?13),(11,?14),(12,?15),(13,?16),(14,?17),(15,?18))
    SELECT input.slot FROM input CROSS JOIN channel_event_authority a
    WHERE input.event IS NOT NULL AND a.job=CAST(?1 AS BLOB)
    AND a.channel=CAST(?2 AS BLOB) AND a.event=input.event AND a.allowed=1";
const SCHEMA: &str = "
CREATE TABLE channel_projection_work(
 job BLOB NOT NULL CHECK(length(job)=16),channel BLOB NOT NULL CHECK(length(channel)=32),
 next_rank INTEGER NOT NULL CHECK(next_rank>=0),state BLOB,context BLOB NOT NULL,
 PRIMARY KEY(job,channel)
) WITHOUT ROWID;
CREATE TABLE channel_event_authority(
 job BLOB NOT NULL CHECK(length(job)=16),channel BLOB NOT NULL CHECK(length(channel)=32),
 event BLOB NOT NULL CHECK(length(event)=32),rank INTEGER NOT NULL CHECK(rank>=0),
 allowed INTEGER NOT NULL,receive INTEGER NOT NULL,accept_root BLOB,after_accept INTEGER NOT NULL,
 kind INTEGER NOT NULL,author BLOB NOT NULL CHECK(length(author)=32),
 PRIMARY KEY(job,channel,event),UNIQUE(job,channel,rank)
) WITHOUT ROWID;
CREATE INDEX channel_authority_kind ON channel_event_authority(job,channel,kind,rank);
CREATE INDEX channel_authority_author_kind ON channel_event_authority(job,channel,kind,author,rank);
CREATE TABLE channel_departure_facts(
 job BLOB NOT NULL,channel BLOB NOT NULL,member TEXT NOT NULL,event BLOB NOT NULL,account BLOB,
 PRIMARY KEY(job,channel,member,event)
) WITHOUT ROWID;
CREATE TABLE channel_membership_snapshots(
 job BLOB NOT NULL,channel BLOB NOT NULL,rank INTEGER NOT NULL,state BLOB NOT NULL,
 PRIMARY KEY(job,channel,rank)
) WITHOUT ROWID;";

#[derive(Serialize, Deserialize, Default)]
struct Context {
    known_local: bool,
    ownership: Option<EventId>,
    departure_accounts: HashMap<String, [u8; 32]>,
    bindings: HashMap<String, crate::discovery::Announce>,
    roots: HashMap<String, (PublicIdentity, EventId, Option<EventId>, bool)>,
}
#[derive(Clone)]
pub(in crate::node) struct ProjectionFacts {
    pub(super) profile: Arc<ProfileStorage>,
    pub(super) job: [u8; 16],
    pub(super) channel: ConversationId,
    source_revision: i64,
    source_job: [u8; 16],
    append_only_network: bool,
    pub(super) _query_lease: Option<Arc<super::checkpoint::causal::Query>>,
}
fn invalid(message: &str) -> LogError {
    LogError::CorruptFile(message.into())
}
fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, LogError> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .serialize(value)
        .map_err(|e| invalid(&e.to_string()))
}
fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, LogError> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(bytes.len() as u64)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(|e| invalid(&e.to_string()))
}
type ProjectionRow = (i64, Option<Vec<u8>>, Vec<u8>);

/// Copy bounded rows under the source guard. Decoding and member paging
/// must run after releasing it because paging acquires its own guard.
pub(super) struct ProjectionSnapshot {
    facts: ProjectionFacts,
    authority: AuthoritySnapshot,
    row: Option<ProjectionRow>,
}
impl ProjectionSnapshot {
    pub(super) fn restore(
        self,
        publication: Option<crate::node::channel_account_authority::PublicationCheck<'_>>,
    ) -> Result<(MembershipReducer, i64), LogError> {
        let authority = self.authority.restore()?;
        let mut reducer = MembershipReducer::new(self.facts.channel);
        let next = if let Some((rank, state, context)) = self.row {
            let context: Context = decode(&context)?;
            reducer.prior = state
                .as_deref()
                .map(ChannelState::decode_current)
                .transpose()
                .map_err(|e| invalid(&e.to_string()))?;
            reducer.known_local = context.known_local;
            reducer.ownership = context.ownership;
            reducer.departure_accounts = context.departure_accounts;
            reducer.bindings = context.bindings;
            reducer.roots = context.roots;
            rank
        } else {
            0
        };
        reducer.authority = authority;
        let members: Vec<_> = reducer
            .roots
            .values()
            .map(|(public, membership_event, acceptance_event, _)| {
                super::super::channel_account_authority::LegacyAccountMember {
                    public: public.clone(),
                    membership_event: *membership_event,
                    acceptance_event: *acceptance_event,
                }
            })
            .collect();
        reducer
            .authority
            .prepare_legacy_members_checked(members.iter(), true, publication)?;
        reducer.history = Some(Arc::new(self.facts));
        Ok((reducer, next))
    }
}
impl ProjectionFacts {
    pub(super) fn initialize(c: &Connection, fresh: bool) -> Result<(), LogError> {
        if fresh {
            c.execute_batch(SCHEMA)?;
        }
        crate::storage::profile::manifest::validate_ddl(c, SCHEMA)?;
        super::super::channel_account_authority::AuthorityHistory::initialize(c, fresh)
    }
    pub(super) fn snapshot_charge(
        profile: &ProfileStorage,
        job: [u8; 16],
        channel: ConversationId,
    ) -> Result<usize, LogError> {
        profile.database().read(|c| {
            let bytes:i64=c.query_row("SELECT COALESCE((SELECT COALESCE(length(state),0)+length(context) FROM channel_projection_work WHERE job=?1 AND channel=?2),0)+COALESCE((SELECT length(state) FROM channel_authority_current WHERE job=?1 AND channel=?2),0)",params![job.as_slice(),channel.as_bytes().as_slice()],|r|r.get(0))?;
            usize::try_from(bytes).ok().and_then(|n|n.checked_mul(3)).ok_or(LogError::RepositoryCounterExhausted)
        })
    }
    pub(super) fn load(
        profile: Arc<ProfileStorage>,
        job: [u8; 16],
        channel: ConversationId,
    ) -> Result<(MembershipReducer, i64), LogError> {
        Self::load_bound(profile, job, job, channel)
    }
    pub(super) fn load_bound(
        profile: Arc<ProfileStorage>,
        job: [u8; 16],
        source_job: [u8; 16],
        channel: ConversationId,
    ) -> Result<(MembershipReducer, i64), LogError> {
        profile
            .database()
            .read(|c| Self::capture_on(c, profile.clone(), job, source_job, channel, None))?
            .restore(None)
    }

    pub(super) fn capture_on(
        c: &Connection,
        profile: Arc<ProfileStorage>,
        job: [u8; 16],
        source_job: [u8; 16],
        channel: ConversationId,
        published_revision: Option<i64>,
    ) -> Result<ProjectionSnapshot, LogError> {
        let authority = AuthorityHistory::capture_on(
            c,
            profile.clone(),
            job,
            source_job,
            channel,
            published_revision,
        )?;
        let row = c
            .prepare_cached(LOAD_PROJECTION_SQL)?
            .query_row(
                params![job.as_slice(), channel.as_bytes().as_slice()],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<Vec<u8>>>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                    ))
                },
            )
            .optional()?;
        Ok(ProjectionSnapshot {
            facts: Self {
                profile,
                job,
                channel,
                source_revision: authority.source_revision(),
                source_job,
                append_only_network: false,
                _query_lease: None,
            },
            authority,
            row,
        })
    }
    fn guard_on(&self, c: &Connection) -> Result<(), LogError> {
        if self.append_only_network {
            return super::graph::require_source_prefix_on(
                c,
                self.channel,
                self.source_job,
                self.source_revision,
            );
        }
        super::graph::require_source_on(c, self.channel, self.source_job, self.source_revision)
    }
    pub(super) fn allow_network_prefix(&mut self) {
        self.append_only_network = true;
    }
    pub(super) fn contains_event(&self, event: EventId) -> Result<bool, LogError> {
        self.profile.database().read(|c| {self.guard_on(c)?;c.query_row("SELECT EXISTS(SELECT 1 FROM channel_event_authority WHERE job=?1 AND channel=?2 AND event=?3)",params![self.job.as_slice(),self.channel.as_bytes().as_slice(),event.as_bytes().as_slice()],|r|r.get(0)).map_err(Into::into)})
    }
    pub(super) fn latest_authorized_event(
        &self,
        kind: EventKind,
        author: Option<&[u8; 32]>,
    ) -> Result<Option<EventId>, LogError> {
        self.profile.database().read(|c| {
            self.guard_on(c)?;
            let value:Option<Vec<u8>>=c.query_row("SELECT event FROM channel_event_authority WHERE job=?1 AND channel=?2 AND kind=?3 AND allowed=1 AND (?4 IS NULL OR author=?4) ORDER BY rank DESC LIMIT 1",params![self.job.as_slice(),self.channel.as_bytes().as_slice(),kind as i64,author.map(|a|a.as_slice())],|r|r.get(0)).optional()?;
            value.map(|value|value.try_into().map(EventId::new).map_err(|_|invalid("invalid authority event identity"))).transpose()
        })
    }
    pub(super) fn authorized_page<const N: usize>(
        &self,
        mut events: [Option<EventId>; N],
    ) -> Result<[Option<EventId>; N], LogError> {
        self.profile.database().read(|c| {
            self.guard_on(c)?;
            const { assert!(N <= 16) };
            if N >= 8 && events.iter().flatten().count() >= 8 {
                let mut args = [None; 18];
                args[0] = Some(self.job.as_slice());
                args[1] = Some(self.channel.as_bytes().as_slice());
                for (slot, event) in args[2..].iter_mut().zip(&events) {
                    *slot = event.as_ref().map(|id| id.as_bytes().as_slice());
                }
                let mut allowed = [None; N];
                let mut stmt = c.prepare_cached(AUTHORIZED_RUN_SQL)?;
                let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
                while let Some(row) = rows.next()? {
                    let index: usize = row.get(0)?;
                    let event = events
                        .get(index)
                        .copied()
                        .flatten()
                        .ok_or_else(|| invalid("invalid authority slot"))?;
                    allowed[index] = Some(event);
                }
                return Ok(allowed);
            }
            let mut lookup = c.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM channel_event_authority
                 WHERE job=CAST(?1 AS BLOB) AND channel=CAST(?2 AS BLOB)
                 AND event=CAST(?3 AS BLOB) AND allowed=1)",
            )?;
            for slot in &mut events {
                let Some(event) = *slot else { continue };
                let allowed: bool = lookup.query_row(
                    params![
                        self.job.as_slice(),
                        self.channel.as_bytes().as_slice(),
                        event.as_bytes().as_slice()
                    ],
                    |r| r.get(0),
                )?;
                if !allowed {
                    *slot = None;
                }
            }
            Ok(events)
        })
    }
    pub(super) fn parents_authorized(
        &self,
        event: EventId,
        graph: &impl AuthorityGraph,
    ) -> Result<bool, LogError> {
        let mut key = vec![5];
        key.extend_from_slice(event.as_bytes());
        Ok(!super::graph::any_fact(
            graph,
            &key,
            |after| {
                self.profile.database().read(|c| {
                self.guard_on(c)?;
                c.query_row("SELECT p.parent,COALESCE(a.allowed,0) FROM retained_event_parents p LEFT JOIN channel_event_authority a ON a.job=?1 AND a.channel=?2 AND a.event=p.parent WHERE p.domain=?3 AND p.child=?4 AND p.parent>COALESCE(?5,x'') ORDER BY p.parent LIMIT 1",params![self.job.as_slice(),self.channel.as_bytes().as_slice(),DOMAIN.as_slice(),event.as_bytes().as_slice(),after],|r|Ok((r.get(0)?,r.get::<_,bool>(1)?))).optional().map_err(Into::into)
            })
            },
            |allowed| Ok(!allowed),
        )?)
    }
    pub(super) fn after_accept(
        &self,
        reducer: &MembershipReducer,
        header: &EventHeader,
        graph: &impl AuthorityGraph,
    ) -> Result<bool, LogError> {
        let Some(accept) = reducer
            .prior
            .as_ref()
            .and_then(ChannelState::accepted_event_id)
        else {
            return Ok(false);
        };
        if header.id == accept {
            return Ok(true);
        }
        let mut key = vec![6];
        key.extend_from_slice(accept.as_bytes());
        key.extend_from_slice(header.id.as_bytes());
        super::graph::any_fact(
            graph,
            &key,
            |after| {
                self.profile.database().read(|c| {
                self.guard_on(c)?;
                c.query_row("SELECT p.parent,COALESCE(a.after_accept=1 AND a.accept_root=?5,0) FROM retained_event_parents p LEFT JOIN channel_event_authority a ON a.job=?1 AND a.channel=?2 AND a.event=p.parent WHERE p.domain=?3 AND p.child=?4 AND p.parent>COALESCE(?6,x'') ORDER BY p.parent LIMIT 1",params![self.job.as_slice(),self.channel.as_bytes().as_slice(),DOMAIN.as_slice(),header.id.as_bytes().as_slice(),accept.as_bytes().as_slice(),after],|r|Ok((r.get(0)?,r.get::<_,bool>(1)?))).optional().map_err(Into::into)
            })
            },
            Ok,
        )
    }
    pub(super) fn departure_blocks(
        &self,
        member: &str,
        event: EventId,
        graph: &impl AuthorityGraph,
    ) -> Result<bool, LogError> {
        let mut key = vec![2];
        key.extend_from_slice(member.as_bytes());
        super::graph::any_fact(
            graph,
            &key,
            |after| {
                self.profile.database().read(|c| {
                self.guard_on(c)?;
                let bytes:Option<Vec<u8>>=c.query_row("SELECT event FROM channel_departure_facts WHERE job=?1 AND channel=?2 AND member=?3 AND event>COALESCE(?4,x'') ORDER BY event LIMIT 1",params![self.job.as_slice(),self.channel.as_bytes().as_slice(),member,after],|r|r.get(0)).optional()?;
                bytes.map(|bytes| {let id=EventId::new(bytes.as_slice().try_into().map_err(|_|invalid("invalid departure event identity"))?);Ok((bytes,id))}).transpose()
            })
            },
            |id| Ok(!graph.descends(event, id)?),
        )
    }

    pub(super) fn pending_departure_after(
        &self,
        member: &str,
        authority: &super::super::channel_account_authority::AccountAuthority,
        after: Option<EventId>,
    ) -> Result<Option<(EventId, bool)>, LogError> {
        let row: Option<(Vec<u8>, Option<Vec<u8>>)> = self.profile.database().read(|c| {
            self.guard_on(c)?;
            c.query_row(
                "SELECT event,account FROM channel_departure_facts WHERE job=?1 AND channel=?2 AND member=?3 AND event>COALESCE(?4,x'') ORDER BY event LIMIT 1",
                params![self.job.as_slice(),self.channel.as_bytes().as_slice(),member,after.as_ref().map(|id|id.as_bytes().as_slice())],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional().map_err(Into::into)
        })?;
        let Some((event, account)) = row else {
            return Ok(None);
        };
        let event = EventId::new(
            event
                .try_into()
                .map_err(|_| invalid("invalid departure identity"))?,
        );
        let account = account
            .map(|bytes| {
                bytes
                    .try_into()
                    .map_err(|_| invalid("invalid departure account"))
            })
            .transpose()?
            .or(authority.legacy_departure_account(event)?);
        let pending = account.is_none_or(|account| authority.account_grant(&account).is_none())
            || authority.legacy_departure_current(event)?;
        Ok(Some((event, pending)))
    }

    #[cfg(test)]
    pub(super) fn pending_departure(
        &self,
        member: &str,
        authority: &super::super::channel_account_authority::AccountAuthority,
    ) -> Result<bool, LogError> {
        let mut after = None;
        while let Some((event, pending)) = self.pending_departure_after(member, authority, after)? {
            if pending {
                return Ok(true);
            }
            after = Some(event);
        }
        Ok(false)
    }
    pub(super) fn checkpoint_on(
        &self,
        c: &Connection,
        reducer: &mut MembershipReducer,
        header: &EventHeader,
        rank: i64,
        decision: (bool, bool),
        own: &str,
    ) -> Result<bool, LogError> {
        let (allowed, after_accept) = decision;
        let state = reducer.prior.as_mut();
        if let Some(state) = state {
            state.set_identity(own.to_owned());
            reducer.known_local |= state.is_member(own);
        }
        let accept = reducer
            .prior
            .as_ref()
            .and_then(ChannelState::accepted_event_id);
        let receive = reducer.prior.as_ref().is_some_and(|state| {
            reducer.known_local
                && !state.is_dissolved()
                && !state.pending_invite()
                && state.is_accepted_member(&header.author.user_id())
                && header.author.user_id() != own
                && (accept.is_none() || after_accept)
        });
        c.execute(
            "INSERT INTO channel_event_authority VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                self.job.as_slice(),
                self.channel.as_bytes().as_slice(),
                header.id.as_bytes().as_slice(),
                rank,
                allowed,
                receive,
                accept.as_ref().map(|id| id.as_bytes().as_slice()),
                after_accept,
                header.kind as i64,
                header.author.ed25519_pub().as_slice()
            ],
        )?;
        for (member, event) in &reducer.departures {
            c.execute(
                "INSERT OR IGNORE INTO channel_departure_facts VALUES(?1,?2,?3,?4,?5)",
                params![
                    self.job.as_slice(),
                    self.channel.as_bytes().as_slice(),
                    member,
                    event.as_bytes().as_slice(),
                    reducer
                        .departure_accounts
                        .get(member)
                        .map(|account| account.as_slice())
                ],
            )?;
        }
        reducer.authority.checkpoint_on(c)?;
        reducer.authorized.clear();
        reducer.departures.clear();
        reducer.departure_accounts.clear();
        if let Some(state) = &reducer.prior {
            reducer.bindings.retain(|member, _| state.is_member(member));
        }
        let state = reducer
            .prior
            .as_ref()
            .map(ChannelState::encode_current)
            .transpose()
            .map_err(|e| invalid(&e.to_string()))?;
        let context = encode(&Context {
            known_local: reducer.known_local,
            ownership: reducer.ownership,
            departure_accounts: reducer.departure_accounts.clone(),
            bindings: reducer.bindings.clone(),
            roots: reducer.roots.clone(),
        })?;
        c.execute("INSERT INTO channel_projection_work VALUES(?1,?2,?3,?4,?5) ON CONFLICT(job,channel) DO UPDATE SET next_rank=excluded.next_rank,state=excluded.state,context=excluded.context",
            params![self.job.as_slice(),self.channel.as_bytes().as_slice(),rank.checked_add(1).ok_or(LogError::RepositoryCounterExhausted)?,state,context])?;
        if is_membership_control(header.kind)
            && let Some(state) = state
        {
            c.execute(
                "INSERT INTO channel_membership_snapshots VALUES(?1,?2,?3,?4)",
                params![
                    self.job.as_slice(),
                    self.channel.as_bytes().as_slice(),
                    rank,
                    state
                ],
            )?;
        }
        Ok(receive)
    }
}
pub(super) fn is_membership_control(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::MembershipChange
            | EventKind::ChannelRename
            | EventKind::ChannelDissolve
            | EventKind::ChannelAccept
            | EventKind::ChannelLeave
            | EventKind::ChannelOwnerTransfer
            | EventKind::ChannelAccountAuthority
            | EventKind::ChannelDeviceInheritance
    )
}
