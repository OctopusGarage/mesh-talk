//! Bounded authority advancement. A reordered control replaces only derived
//! authority facts; consumed receiver checkpoints never participate in replay.
use super::*;
use crate::{
    eventlog::sync::network::{PreparationBudget, PreparationStep},
    eventlog::{
        event::EventKind,
        repository::{
            EventRepository,
            order::{
                CausalOrder, OrderGeneration, OrderReadState, OrderReadiness, OrderWorkBudget,
            },
            pages::PageBudget,
        },
    },
    identity::device::DeviceIdentity,
    node::channel::{
        graph::{AuthorityGraph, preparing::PreparingGraph},
        projection_facts::{ProjectionFacts, is_membership_control},
    },
};

const HEADER_CHARGE: usize = std::mem::size_of::<crate::eventlog::repository::EventHeader>();
const SCHEMA:&str="
CREATE TABLE channel_source_scan(singleton INTEGER PRIMARY KEY CHECK(singleton=1),ordinal INTEGER NOT NULL CHECK(ordinal>=-1));
CREATE TABLE channel_dirty(channel BLOB PRIMARY KEY CHECK(length(channel)=32)) WITHOUT ROWID;
CREATE TABLE channel_replica_preferences(job BLOB NOT NULL,channel BLOB NOT NULL,member TEXT NOT NULL,lamport BLOB NOT NULL CHECK(length(lamport)=8),event BLOB NOT NULL CHECK(length(event)=32),enabled INTEGER NOT NULL CHECK(enabled IN(0,1)),PRIMARY KEY(job,channel,member)) WITHOUT ROWID;
";
pub(super) fn initialize(c: &Connection, fresh: bool) -> Result<(), LogError> {
    if fresh {
        c.execute_batch(SCHEMA)?;
        c.execute("INSERT INTO channel_source_scan VALUES(1,-1)", [])?;
    }
    crate::storage::profile::manifest::validate_ddl(c, SCHEMA)
}

pub(super) use crate::node::channel::graph::require_source_on;

impl ChannelCheckpointStore {
    /// Discover at most one committed metadata page. Even a retired/non-channel
    /// row advances the cursor, so a large unrelated history cannot force a scan.
    pub(in crate::node) fn discover_step(
        &self,
        repository: &EventRepository,
    ) -> Result<bool, LogError> {
        let after: i64 = self.profile.database().read(|c| {
            self.check_account_on(c)?;
            c.query_row(
                "SELECT ordinal FROM channel_source_scan WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })?;
        let page = repository.committed_headers_page((after >= 0).then_some(after), 128)?;
        let Some(last) = page.last().map(|row| row.ordinal) else {
            return Ok(false);
        };
        self.profile.database().transaction(|c| {
            self.check_account_on(c)?;
            for row in &page {
                if !row.active {
                    continue;
                }
                let known = row.header.kind == EventKind::MembershipChange
                    || self.has_local_channel_checkpoint_on(c, row.header.conversation)?;
                if known {
                    c.execute(
                        "INSERT OR IGNORE INTO channel_dirty VALUES(?1)",
                        [row.header.conversation.as_bytes().as_slice()],
                    )?;
                    work::queue_discovered_on(c, row.header.conversation, row.ordinal)?;
                }
            }
            if c.execute(
                "UPDATE channel_source_scan SET ordinal=?2 WHERE singleton=1 AND ordinal=?1",
                params![after, last],
            )? != 1
            {
                return Err(LogError::StaleCursor);
            }
            Ok(())
        })?;
        Ok(true)
    }

    /// Compatibility wrapper for callers that use the standard finite turn.
    pub(in crate::node) fn project_step(
        &self,
        repository: &EventRepository,
        me: &DeviceIdentity,
        channel: ConversationId,
    ) -> Result<bool, LogError> {
        Ok(self
            .project_step_with_budget(repository, me, channel, PreparationBudget::default())?
            .ready)
    }

    /// Ordering, old-generation retirement, legacy cuts and one reducer decision
    /// share the caller's budget. Completing a phase yields before the next phase.
    pub(in crate::node) fn project_step_with_budget(
        &self,
        repository: &EventRepository,
        me: &DeviceIdentity,
        channel: ConversationId,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        self.project_step_for_target(repository, me, channel, budget, None, |_| Ok(()))
    }

    // Inspect the queue only under the same guard as the complete, clean,
    // account-bound projection. Retain the order for the ordinary reducer
    // when projection or dirty-marker cleanup is still outstanding.
    fn local_projection_on(
        &self,
        c: &Connection,
        repository: &EventRepository,
        channel: ConversationId,
        inspect: impl FnOnce(&Connection) -> Result<(), LogError>,
    ) -> Result<Option<(OrderGeneration, Option<bool>)>, LogError> {
        self.check_account_on(c)?;
        let Some(generation) = repository.current_order_on(c, &channel, CausalOrder::Logical)?
        else {
            return Ok(None);
        };
        let count =
            i64::try_from(generation.count).map_err(|_| LogError::RepositoryCounterExhausted)?;
        let dirty = self.published_dirty_on(c, channel, generation, count)?;
        if dirty == Some(false) {
            inspect(c)?;
        }
        Ok(Some((generation, dirty)))
    }

    fn published_dirty_on(
        &self,
        c: &Connection,
        channel: ConversationId,
        generation: OrderGeneration,
        count: i64,
    ) -> Result<Option<bool>, LogError> {
        let dirty = c
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM channel_dirty WHERE channel=?1)
                     FROM channel_current WHERE channel=?1 AND source_job=?2
                       AND source_revision=?3 AND next_rank=?4 AND owner_account=?5",
            )?
            .query_row(
                params![
                    channel.as_bytes().as_slice(),
                    generation.job.as_slice(),
                    generation.source_revision,
                    count,
                    self.account.as_slice(),
                ],
                |r| r.get::<_, bool>(0),
            )
            .optional()?;
        if dirty == Some(false) {
            // No cleanup transaction will recheck this observation.
            require_source_on(c, channel, generation.job, generation.source_revision)?;
        }
        Ok(dirty)
    }

    /// Reuse the ordinary reducer, stopping at an immutable network prefix.
    /// The caller retains exact raw-control and destructive-policy fences.
    pub(in crate::node) fn project_network_prefix_step(
        &self,
        repository: &EventRepository,
        me: &DeviceIdentity,
        channel: ConversationId,
        target: OrderGeneration,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        self.project_step_for_target(repository, me, channel, budget, Some(target), |_| Ok(()))
    }

    pub(super) fn project_step_for_target(
        &self,
        repository: &EventRepository,
        me: &DeviceIdentity,
        channel: ConversationId,
        budget: PreparationBudget,
        target: Option<OrderGeneration>,
        inspect_clean: impl FnOnce(&Connection) -> Result<(), LogError>,
    ) -> Result<PreparationStep, LogError> {
        budget.validate()?;
        let order_budget = OrderWorkBudget {
            vertices: budget.rows,
            edges: budget.edges,
            bytes: budget.bytes,
        };
        order_budget.validate()?;
        // A network prefix has a separate cutoff and publication fence.
        let local = if target.is_none() {
            let database = self.profile.database();
            if !repository.uses_database(database) {
                return Err(LogError::StaleCursor);
            }
            database.read(|c| self.local_projection_on(c, repository, channel, inspect_clean))?
        } else {
            None
        };
        let mut work = PreparationStep::default();
        let generation = if let Some((generation, _)) = local {
            generation
        } else {
            let order = repository.order_step(&channel, CausalOrder::Logical, order_budget)?;
            work.rows = order.seeded + order.ranked + order.cleaned;
            work.edges = order.edges;
            work.bytes = order.charged_bytes;
            if order.readiness != OrderReadiness::Ready || work.rows != 0 || work.edges != 0 {
                return Ok(work);
            }
            let Some(generation) = repository.order_generation(&channel, CausalOrder::Logical)?
            else {
                if target.is_some() {
                    return Err(LogError::StaleCursor);
                }
                return Ok(PreparationStep {
                    ready: true,
                    ..work
                });
            };
            generation
        };
        if target.is_some_and(|target| {
            target.job != generation.job
                || target.count > generation.count
                || target.source_revision > generation.source_revision
        }) {
            return Err(LogError::StaleCursor);
        }
        let count = i64::try_from(target.map_or(generation.count, |target| target.count))
            .map_err(|_| LogError::RepositoryCounterExhausted)?;
        if target.is_some() {
            let covered:bool=self.profile.database().read(|c| {
                self.check_account_on(c)?;
                require_source_on(c,channel,generation.job,generation.source_revision)?;
                c.query_row("SELECT COALESCE((SELECT next_rank FROM channel_projection_work WHERE job=?1 AND channel=?2),0)>=?3",params![generation.job.as_slice(),channel.as_bytes().as_slice(),count],|r|r.get(0)).map_err(Into::into)
            })?;
            if covered {
                return Ok(PreparationStep {
                    ready: true,
                    ..work
                });
            }
        }
        let published_dirty = match local {
            Some((_, dirty)) => dirty,
            None => self.profile.database().read(|c| {
                self.check_account_on(c)?;
                self.published_dirty_on(c, channel, generation, count)
            })?,
        };
        if let Some(dirty) = published_dirty {
            if dirty {
                // Discovery can catch up after publication. Retire its work
                // under the revision fence so an append cannot lose a wake.
                self.profile.database().transaction(|c| {
                    self.check_account_on(c)?;
                    require_source_on(c, channel, generation.job, generation.source_revision)?;
                    c.execute(
                        "DELETE FROM channel_dirty WHERE channel=?1",
                        [channel.as_bytes().as_slice()],
                    )?;
                    Ok(())
                })?;
            }
            return Ok(PreparationStep {
                ready: true,
                ..work
            });
        }
        let legacy = self.prepare_legacy_departures(
            repository,
            channel,
            generation.job,
            generation.source_revision,
            count,
            budget,
        )?;
        if !legacy.ready {
            return Ok(legacy);
        }
        let next: i64 = self.profile.database().read(|c| {
            self.check_account_on(c)?;
            require_source_on(c, channel, generation.job, generation.source_revision)?;
            c.query_row("SELECT COALESCE((SELECT next_rank FROM channel_projection_work WHERE job=?1 AND channel=?2),0)",params![generation.job.as_slice(),channel.as_bytes().as_slice()],|r|r.get(0)).map_err(Into::into)
        })?;
        if next == 0 {
            let cleaned = self.cleanup_generation_step_with_limit(
                channel,
                generation.job,
                budget.rows_for(512)?,
            )?;
            if cleaned > 0 {
                return Ok(PreparationStep {
                    rows: cleaned,
                    bytes: cleaned * 512,
                    ..Default::default()
                });
            }
        }
        let snapshot = ProjectionFacts::snapshot_charge(&self.profile, generation.job, channel)?;
        let minimum = snapshot
            .checked_add(HEADER_CHARGE + 256)
            .ok_or(LogError::RepositoryCounterExhausted)?;
        if minimum > budget.bytes {
            return Err(LogError::PageBudgetTooSmall { required: minimum });
        }
        if next > count {
            return Err(invalid("channel reducer cursor exceeds source"));
        }
        let own = me.public().user_id();
        if next < count {
            let OrderReadState::Ready(page) = repository.causal_headers_after_rank(
                &channel,
                CausalOrder::Logical,
                generation.job,
                next - 1,
                PageBudget {
                    rows: 1,
                    bytes: budget.bytes,
                },
            )?
            else {
                return Ok(work);
            };
            if let Some(header) = page.items.into_iter().next() {
                if budget.rows < 2 {
                    return Err(LogError::InvalidPageBudget);
                }
                work.rows = 1;
                work.bytes = HEADER_CHARGE;
                let binding = crate::node::channel::graph::preparing::DecisionBinding {
                    job: generation.job,
                    source_job: generation.job,
                    revision: target
                        .map_or(generation.source_revision, |target| target.source_revision),
                    channel,
                    event: header.id,
                };
                let open_graph = if target.is_some() {
                    PreparingGraph::open_network_prefix
                } else {
                    PreparingGraph::open
                };
                let graph = open_graph(
                    self.profile.clone(),
                    repository,
                    binding,
                    PreparationBudget {
                        rows: budget.rows - 1,
                        edges: budget.edges,
                        bytes: budget.bytes - HEADER_CHARGE,
                    },
                )?;
                let prepared = graph.prepare()?;
                let graph_work = graph.work();
                if !prepared
                    || graph_work.rows != 0
                    || graph_work.edges != 0
                    || graph_work.bytes != 0
                {
                    return Ok(add_work(work, graph_work));
                }
                let (mut reducer, actual) =
                    ProjectionFacts::load(self.profile.clone(), generation.job, channel)?;
                if actual != next {
                    return Err(LogError::StaleCursor);
                }
                work.bytes += snapshot;
                let graph = open_graph(
                    self.profile.clone(),
                    repository,
                    binding,
                    PreparationBudget {
                        rows: budget.rows - 1,
                        edges: budget.edges,
                        bytes: budget.bytes - work.bytes,
                    },
                )?
                .for_replay();
                let processed = self
                    .profile
                    .database()
                    .read(|c| Self::processed_on(c, channel, header.id))?;
                let needs_crypto = !processed
                    && matches!(
                        header.kind,
                        EventKind::KeyRotation | EventKind::ChannelDeviceInheritance
                    );
                let event = if is_membership_control(header.kind)
                    || needs_crypto
                    || matches!(
                        header.kind,
                        EventKind::ChannelReplica | EventKind::ChannelJoinHistory
                    ) {
                    let event = graph.event(header.id)?;
                    if graph.suspend_if_pending()? {
                        return Ok(add_work(work, graph.work()));
                    }
                    Some(
                        event
                            .ok_or_else(|| invalid("channel control disappeared"))?
                            .into_owned(),
                    )
                } else {
                    None
                };
                let activity_before = super::activity::Before::capture(&reducer, &header);
                let allowed = if is_membership_control(header.kind) {
                    reducer.step(
                        event
                            .as_ref()
                            .ok_or_else(|| invalid("missing channel control"))?,
                        &graph,
                    )?
                } else {
                    reducer.step_header(&header, &graph)?
                };
                if graph.suspend_if_pending()? {
                    return Ok(add_work(work, graph.work()));
                }
                // Open authenticated control payloads outside the database mutex.
                // Only immutable preparation occurs before the guarded commit.
                let mut distributions = Vec::new();
                if needs_crypto
                    && let (Some(event), Some(state)) = (event.as_ref(), reducer.prior.as_ref())
                {
                    if event.kind == EventKind::KeyRotation
                        && !state.is_dissolved()
                        && state.is_accepted_member(&event.author.user_id())
                        && let Some(sealed) = super::super::SealedKeys::decode(&event.ciphertext)
                        && let Some(author) = state
                            .members()
                            .iter()
                            .find(|p| p.user_id() == event.author.user_id())
                        && let Some(distribution) =
                            super::super::open_my_skd(me, &author.x25519_pub, &sealed)
                    {
                        distributions.push((
                            crate::node::channel_account_bootstrap::ReceiveDistribution {
                                author: author.clone(),
                                epoch: sealed.epoch,
                                distribution,
                            },
                            false,
                        ));
                    }
                    if event.kind == EventKind::ChannelDeviceInheritance {
                        for distribution in
                            crate::node::channel_account_bootstrap::open_receive_distributions(
                                me,
                                state,
                                event,
                                &reducer.authority,
                                &graph,
                            )?
                        {
                            distributions.push((distribution, true));
                        }
                    }
                }
                if graph.suspend_if_pending()? {
                    return Ok(add_work(work, graph.work()));
                }
                let activity = activity_before.finish(&reducer, &header, event.as_ref(), &own);
                let facts = reducer
                    .history
                    .as_ref()
                    .ok_or_else(|| invalid("missing channel projection owner"))?
                    .clone();
                let after_accept = facts.after_accept(&reducer, &header, &graph)?;
                if graph.suspend_if_pending()? {
                    return Ok(add_work(work, graph.work()));
                }
                self.profile.database().transaction(|c| {
                    self.check_account_on(c)?;
                    require_source_on(c,channel,generation.job,generation.source_revision)?;
                    let actual:i64=c.query_row("SELECT COALESCE((SELECT next_rank FROM channel_projection_work WHERE job=?1 AND channel=?2),0)",params![generation.job.as_slice(),channel.as_bytes().as_slice()],|r|r.get(0))?;
                    if actual!=next {return Err(LogError::StaleCursor);}
                    for (distribution,refresh) in &distributions {
                        let author=distribution.author.user_id();
                        let epoch=distribution.epoch;
                        let distribution=&distribution.distribution;
                        if *refresh { Self::refresh_distribution_on(c,channel,&author,epoch,distribution)?; }
                        else { Self::install_distribution_on(c,channel,&author,epoch,distribution)?; }
                    }
                    if needs_crypto && !distributions.is_empty() { c.execute("INSERT OR IGNORE INTO channel_processed VALUES(?1,?2,2)",params![channel.as_bytes().as_slice(),header.id.as_bytes().as_slice()])?; }
                    super::activity::install_on(c,generation.job,channel,header.id,next,activity.as_ref())?;
                    if allowed && crate::node::temporary::marked(channel) {
                        crate::node::temporary::project_on(c,channel,header.kind,header.wall_clock,event.as_ref(),reducer.prior.as_ref().is_some_and(ChannelState::is_dissolved))?;
                    }
                    if let Some(event)=&event {
                        super::sharing::install_on(c,generation.job,event,allowed,&own)?;
                        crate::node::join_history::index_control_on(c,generation.job,channel,event,next)?;
                    }
                    if header.kind == EventKind::ChannelReplica
                        && reducer.prior.as_ref().is_some_and(|state| !state.is_dissolved() && state.is_accepted_member(&header.author.user_id()))
                        && let Some(event)=&event
                        && let [enabled @ 0..=1]=event.ciphertext.as_slice()
                    {
                        c.execute("INSERT INTO channel_replica_preferences VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(job,channel,member) DO UPDATE SET lamport=excluded.lamport,event=excluded.event,enabled=excluded.enabled WHERE (excluded.lamport,excluded.event)>(lamport,event)",params![generation.job.as_slice(),channel.as_bytes().as_slice(),header.author.user_id(),header.lamport.to_be_bytes().as_slice(),header.id.as_bytes().as_slice(),*enabled==1])?;
                    }
                    super::recall::wake_on(c,channel,header.id)?;
                    let admitted=facts.checkpoint_on(c,&mut reducer,&header,next,(allowed,after_accept),&own)?;
                    graph.complete_on(c)?;
                    if matches!(header.kind,EventKind::Message|EventKind::FileManifest|EventKind::Delete|EventKind::ChannelDeviceInheritance) && !processed {
                        c.execute("INSERT INTO channel_pending(channel,event,ordinal,reason,author,kind,admitted) VALUES(?1,?2,?3,?7,?4,?5,?6) ON CONFLICT(channel,event) DO UPDATE SET ordinal=excluded.ordinal,admitted=excluded.admitted,reason=CASE WHEN channel_pending.attempt_job<>?8 THEN excluded.reason ELSE channel_pending.reason END",params![channel.as_bytes().as_slice(),header.id.as_bytes().as_slice(),next,header.author.user_id(),header.kind as i64,admitted,0,generation.job.as_slice()])?;
                    }
                    Ok(())
                })?;
                return Ok(add_work(work, graph.work()));
            }
            return Ok(work);
        }
        let (reducer, actual) =
            ProjectionFacts::load(self.profile.clone(), generation.job, channel)?;
        if actual != next {
            return Err(LogError::StaleCursor);
        }
        if target.is_some() {
            // Prefix readiness never certifies the current whole source and
            // therefore cannot replace channel_current or clear dirty work.
            return Ok(PreparationStep {
                ready: true,
                ..work
            });
        }
        work.bytes = snapshot;
        self.profile.database().transaction(|c| {
            self.check_account_on(c)?;
            require_source_on(c, channel, generation.job, generation.source_revision)?;
            if let Some(state) = &reducer.prior {
                Self::install_current_on(
                    c,
                    state,
                    generation.job,
                    generation.source_revision,
                    next,
                    &self.account,
                    reducer.known_local,
                )?;
            }
            c.execute(
                "DELETE FROM channel_dirty WHERE channel=?1",
                [channel.as_bytes().as_slice()],
            )?;
            Ok(())
        })?;
        Ok(PreparationStep {
            ready: true,
            ..work
        })
    }

    fn refresh_distribution_on(
        c: &Connection,
        channel: ConversationId,
        author: &str,
        epoch: u64,
        distribution: &SenderKeyDistribution,
    ) -> Result<(), LogError> {
        let bytes:Option<Vec<u8>>=c.query_row("SELECT checkpoint FROM channel_receivers WHERE channel=?1 AND author=?2 AND epoch=?3",params![channel.as_bytes().as_slice(),author,epoch.to_be_bytes().as_slice()],|r|r.get(0)).optional()?;
        let Some(bytes) = bytes.map(Zeroizing::new) else {
            return Self::install_distribution_on(c, channel, author, epoch, distribution);
        };
        let candidate = ChannelState::refreshed_receiver_checkpoint(&bytes, distribution)
            .map_err(|e| invalid(&e.to_string()))?;
        let mut distribution = ChannelState::checkpoint_distribution(&candidate)
            .map_err(|e| invalid(&e.to_string()))?;
        let position = distribution.n;
        zeroize::Zeroize::zeroize(&mut distribution.chain_key);
        if candidate.as_slice() != bytes.as_slice()
            && c.execute("UPDATE channel_receivers SET revision=revision+1,key_revision=key_revision+1,checkpoint=?4,next_n=?5 WHERE channel=?1 AND author=?2 AND epoch=?3 AND revision<9223372036854775807 AND key_revision<9223372036854775807",params![channel.as_bytes().as_slice(),author,epoch.to_be_bytes().as_slice(),candidate.as_slice(),i64::from(position)])?!=1 {
            return Err(LogError::RepositoryCounterExhausted);
        }
        let revision: i64 = c.query_row(
            "SELECT key_revision FROM channel_receivers WHERE channel=?1 AND author=?2 AND epoch=?3",
            params![
                channel.as_bytes().as_slice(),
                author,
                epoch.to_be_bytes().as_slice()
            ],
            |r| r.get(0),
        )?;
        Self::wake_chain_on(c, channel, author, epoch, revision, position)?;
        Ok(())
    }
}

impl ChannelCheckpointStore {
    /// Validate one bounded header page and at most one legacy parent cut per
    /// turn. Candidate facts are independent of canonical membership replay.
    fn prepare_legacy_departures(
        &self,
        repository: &EventRepository,
        channel: ConversationId,
        job: [u8; 16],
        revision: i64,
        count: i64,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        let retired=self.profile.database().transaction(|c| {
            self.check_account_on(c)?;require_source_on(c,channel,job,revision)?;
            let old:Option<(Vec<u8>,Vec<u8>,Vec<u8>)>=c.query_row("SELECT source_job,selection,query FROM channel_legacy_cuts WHERE channel=?1 AND source_job<>?2 LIMIT 1",params![channel.as_bytes().as_slice(),job.as_slice()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
            let Some((source,selection,query))=old else{return Ok(false);};
            c.execute("UPDATE event_ancestry_queries SET retired=1 WHERE query=?1",[&selection])?;
            c.execute("DELETE FROM event_ancestry_selection WHERE query=?1",[&selection])?;
            c.execute("UPDATE channel_projection_queries SET retired=1 WHERE job=?1",[&query])?;
            c.execute("DELETE FROM channel_legacy_cuts WHERE source_job=?1 AND channel=?2",params![source,channel.as_bytes().as_slice()])?;
            Ok(true)
        })?;
        if retired {
            return Ok(PreparationStep {
                rows: 1,
                bytes: 64,
                ..Default::default()
            });
        }
        let cleaned =
            self.cleanup_generation_step_with_limit(channel, job, budget.rows_for(512)?)?;
        if cleaned > 0 {
            return Ok(PreparationStep {
                rows: cleaned,
                bytes: cleaned * 512,
                ..Default::default()
            });
        }
        let (next, rebuilding): (i64, bool) = self.profile.database().transaction(|c| {
            self.check_account_on(c)?;
            require_source_on(c, channel, job, revision)?;
            c.execute(
                "INSERT OR IGNORE INTO channel_legacy_scan VALUES(?1,?2,0,0)",
                params![job.as_slice(), channel.as_bytes().as_slice()],
            )?;
            c.query_row(
                "SELECT next_rank,rebuilding FROM channel_legacy_scan WHERE job=?1 AND channel=?2",
                params![job.as_slice(), channel.as_bytes().as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(Into::into)
        })?;
        if rebuilding {
            let removed=self.profile.database().transaction(|c| {
                self.check_account_on(c)?;
                require_source_on(c,channel,job,revision)?;
                // A newly discovered legacy future cut changes reducer facts
                // even when the canonical job survives. Retire its scratch
                // together with those facts before replaying the same event.
                crate::node::channel::graph::preparing::retire_selection_on(c,job.as_slice(),channel.as_bytes().as_slice())?;
                for (table,key) in [
                    ("channel_decision_answers","key"),("channel_decision_work","channel"),
                    ("channel_event_authority","event"),("channel_departure_facts","member,event"),
                    ("channel_membership_snapshots","rank"),("channel_causal_states","event"),
                    ("channel_activities","event"),("channel_replica_preferences","member"),
                    ("channel_history_policy_cache","channel"),("channel_history_controls","event"),
                    ("channel_history_pending","event"),("channel_history_scan","channel"),
                    ("channel_history_send_scan","channel"),
                    ("channel_receive_shipments","recipient_ed,recipient_x,grant_account,grant_incarnation,epoch,author"),
                    ("channel_authority_facts","kind,key"),("channel_authority_current","channel"),
                    ("channel_projection_work","channel")
                ] {
                    let sql=format!("DELETE FROM {table} WHERE job=?1 AND channel=?2 AND ({key}) IN (SELECT {key} FROM {table} WHERE job=?1 AND channel=?2 LIMIT ?3)");
                    let removed=c.execute(&sql,params![job.as_slice(),channel.as_bytes().as_slice(),i64::try_from(budget.rows_for(512)?).map_err(|_|LogError::InvalidPageBudget)?])?;
                    if removed!=0 {return Ok(removed);}
                }
                c.execute("UPDATE channel_legacy_scan SET rebuilding=0 WHERE job=?1 AND channel=?2",params![job.as_slice(),channel.as_bytes().as_slice()])?;
                Ok(1)
            })?;
            return Ok(PreparationStep {
                rows: removed,
                bytes: removed * 512,
                ..Default::default()
            });
        }
        if next >= count {
            if next > count {
                // Another projector may have covered a later ordinary prefix.
                // A cursor beyond the actual source still fails closed.
                let actual = repository
                    .order_generation(&channel, CausalOrder::Logical)?
                    .ok_or(LogError::StaleCursor)?;
                if actual.job != job || !u64::try_from(next).is_ok_and(|next| next <= actual.count)
                {
                    return Err(LogError::StaleCursor);
                }
            }
            return Ok(PreparationStep {
                ready: true,
                ..Default::default()
            });
        }
        if budget.bytes < HEADER_CHARGE + 256 {
            return Err(LogError::PageBudgetTooSmall {
                required: HEADER_CHARGE + 256,
            });
        }
        // Inspect the first header before admitting an ordinary batch. A
        // pending cut must retain the full remaining allowance: its reducer may
        // need several facts before it can durably checkpoint one decision.
        let OrderReadState::Ready(mut page) = repository.causal_headers_after_rank(
            &channel,
            CausalOrder::Logical,
            job,
            next - 1,
            PageBudget {
                rows: 1,
                bytes: budget.bytes,
            },
        )?
        else {
            return Ok(PreparationStep::default());
        };
        let first_is_cut = page.items.first().is_some_and(|header| {
            header.kind == EventKind::ChannelLeave && header.ciphertext_bytes == 0
        });
        if !first_is_cut
            && !page.items.is_empty()
            && budget.rows > 1
            && count - next > 1
            && budget.bytes - page.charged_bytes >= HEADER_CHARGE
        {
            let OrderReadState::Ready(tail) = repository.causal_headers_after_rank(
                &channel,
                CausalOrder::Logical,
                job,
                next,
                PageBudget {
                    rows: (budget.rows - 1).min(
                        usize::try_from(count - next - 1)
                            .map_err(|_| LogError::RepositoryCounterExhausted)?,
                    ),
                    bytes: budget.bytes - page.charged_bytes,
                },
            )?
            else {
                return Err(LogError::StaleCursor);
            };
            page.charged_bytes += tail.charged_bytes;
            page.items.reserve_exact(tail.items.len());
            page.items.extend(tail.items);
        }
        let mut through = next;
        let mut candidate = None;
        let mut work = PreparationStep {
            rows: page.items.len(),
            bytes: page.charged_bytes,
            ..Default::default()
        };
        for header in page.items {
            through += 1;
            if header.kind != EventKind::ChannelLeave || header.ciphertext_bytes != 0 {
                continue;
            }
            if !first_is_cut {
                // The ordinary page may look ahead to a leave. Charge that I/O
                // but give its causal cut a fresh full allowance next turn.
                through -= 1;
                break;
            }
            let remaining = PreparationBudget {
                rows: budget.rows - work.rows,
                edges: budget.edges,
                bytes: budget.bytes - work.bytes,
            };
            if remaining.rows >= 2 && remaining.bytes < HEADER_CHARGE + 256 {
                return Err(LogError::PageBudgetTooSmall {
                    required: HEADER_CHARGE * 2 + 256,
                });
            }
            if remaining.rows < 2 {
                // Keep the selected leave at the cursor until a later turn can
                // pay for its cut, but retain any preceding ordinary prefix.
                through -= 1;
                break;
            }
            // Retained headers were admitted only after integrity/signature
            // validation. This empty legacy control needs no body or parent Vec.
            let (cut, charged) =
                self.legacy_cut_step(repository, &header, job, revision, remaining)?;
            work = add_work(work, charged);
            match cut {
                super::causal::LegacyCut::Pending => {
                    through -= 1;
                }
                super::causal::LegacyCut::Ready(value) => {
                    candidate = value.map(|value| (value.event, value.member));
                }
            }
            // Future-cut preparation retains its existing single-cut owner;
            // this turn has admitted no ordinary lookahead beside that cut.
            break;
        }
        if through == next && candidate.is_none() {
            return Ok(work);
        }
        self.profile.database().transaction(|c| {
            self.check_account_on(c)?;
            require_source_on(c,channel,job,revision)?;
            if let Some((event,member))=&candidate {
                use bincode::Options;
                let member_bytes=bincode::DefaultOptions::new().with_fixint_encoding().serialize(member).map_err(|e|invalid(&e.to_string()))?;
                let lifetime=bincode::DefaultOptions::new().with_fixint_encoding().serialize(&(member.membership_event,member.acceptance_event,member.public.ed25519_pub,member.public.x25519_pub)).map_err(|e|invalid(&e.to_string()))?;
                let inserted=c.execute("INSERT OR IGNORE INTO channel_legacy_candidates VALUES(?1,?2,?3,?4,?5)",params![job.as_slice(),channel.as_bytes().as_slice(),event.as_bytes().as_slice(),lifetime,member_bytes])?!=0;
                let started:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM channel_projection_work WHERE job=?1 AND channel=?2 AND next_rank>0)",params![job.as_slice(),channel.as_bytes().as_slice()],|r|r.get(0))?;
                if inserted && started {
                    c.execute("UPDATE channel_legacy_scan SET rebuilding=1 WHERE job=?1 AND channel=?2",params![job.as_slice(),channel.as_bytes().as_slice()])?;
                    c.execute("UPDATE channel_current SET source_revision=-1 WHERE channel=?1 AND source_job=?2",params![channel.as_bytes().as_slice(),job.as_slice()])?;
                }
            }
            if c.execute("UPDATE channel_legacy_scan SET next_rank=?3 WHERE job=?1 AND channel=?2 AND next_rank=?4",params![job.as_slice(),channel.as_bytes().as_slice(),through,next])?!=1 {return Err(LogError::StaleCursor);}
            Ok(())
        })?;
        Ok(work)
    }
}

fn add_work(mut left: PreparationStep, right: PreparationStep) -> PreparationStep {
    left.rows += right.rows;
    left.edges += right.edges;
    left.bytes += right.bytes;
    left
}
