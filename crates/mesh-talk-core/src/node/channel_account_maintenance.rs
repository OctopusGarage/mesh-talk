//! Bounded account-membership maintenance owned by ordinary channel recovery.
use super::{
    Node, NodeError,
    channel_account_authority::{AccountAuthorityControl, AccountGrant, MAX_AUTHORITY_BYTES},
    channel_account_bootstrap::{
        AccountGroupRequest, AccountGroupResponse, DeviceControl, ReceiveDistribution,
        inheritance_account_message,
    },
};
use crate::eventlog::LogError;
use crate::{
    discovery::{Announce, PeerRecord},
    eventlog::{ConversationId, EventKind},
    identity::device::PublicIdentity,
};
use std::{
    collections::{BTreeMap, VecDeque},
    net::SocketAddr,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

#[cfg(test)]
pub(in crate::node) type AccountChannelMaintenanceTestHook =
    dyn Fn(ConversationId) -> bool + Send + Sync;

const MAX_MIGRATIONS: usize = 4096;
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct MigrationAuthorization {
    version: u8,
    account: [u8; 32],
    device: PublicIdentity,
    roots: Vec<(ConversationId, crate::eventlog::EventId)>,
}
/// Local consent/provenance, never synchronized or inferred from an adopted identity.
pub(super) struct ChannelMigrationStore {
    file: crate::storage::record_log::EncryptedRecordLog<MigrationAuthorization>,
    record: MigrationAuthorization,
}
impl ChannelMigrationStore {
    pub(super) fn open(
        path: &std::path::Path,
        password: &str,
        account: [u8; 32],
        own: &PublicIdentity,
    ) -> Result<Self, crate::eventlog::LogError> {
        if path.try_exists()? && std::fs::metadata(path)?.len() > 512 * 1024 {
            return Err(LogError::CorruptFile(
                "channel migration authorization exceeds limit".into(),
            ));
        }
        let (file, records) = crate::storage::record_log::EncryptedRecordLog::<
            MigrationAuthorization,
        >::open(path, password, b"MTCMIG")?;
        let mut record = MigrationAuthorization {
            version: 1,
            account,
            device: own.clone(),
            roots: Vec::new(),
        };
        if records.len() > 1 {
            return Err(LogError::CorruptFile(
                "invalid channel migration authorization".into(),
            ));
        }
        if let Some(stored) = records.into_iter().next() {
            if stored.version != 1
                || stored.account != account
                || stored.roots.len() > MAX_MIGRATIONS
                || stored
                    .roots
                    .windows(2)
                    .any(|pair| pair[0].0.as_bytes() >= pair[1].0.as_bytes())
            {
                return Err(LogError::CorruptFile(
                    "channel migration authorization belongs to another profile or is invalid"
                        .into(),
                ));
            }
            if stored.device == *own {
                record = stored;
            }
        }
        Ok(Self { file, record })
    }
    pub(super) fn permits(&self, channel: ConversationId, root: crate::eventlog::EventId) -> bool {
        self.record.roots.contains(&(channel, root))
    }
    fn authorize(
        &mut self,
        roots: Vec<(ConversationId, crate::eventlog::EventId)>,
    ) -> Result<(), NodeError> {
        let mut next = self.record.clone();
        for (channel, root) in roots {
            next.roots.retain(|entry| entry.0 != channel);
            next.roots.push((channel, root));
        }
        next.roots.sort_unstable_by_key(|entry| *entry.0.as_bytes());
        if next.roots.len() > MAX_MIGRATIONS {
            return Err(NodeError::InvalidInput(
                "channel migration authorization limit reached".into(),
            ));
        }
        if next.roots != self.record.roots {
            self.file
                .rewrite(std::slice::from_ref(&next))
                .map_err(NodeError::Log)?;
            self.record = next;
        }
        Ok(())
    }
}

const MAX_PEERS: usize = 512;
const RETRY: Duration = Duration::from_secs(60);
const REFRESH: Duration = Duration::from_secs(300);
struct Capability {
    public: PublicIdentity,
    routes: Vec<SocketAddr>,
    generation: u64,
    supported: bool,
    proof: Option<Announce>,
    account_hint: Option<String>,
    probe_at: Instant,
    poll_at: Instant,
    poll_failed: bool,
    after: Option<ConversationId>,
    pending: VecDeque<ConversationId>,
    binding_poll_at: Instant,
    binding_failed: bool,
    binding: BindingRotation,
    binding_turn: bool,
}

impl Capability {
    fn has_ready_continuation(&self, now: Instant) -> bool {
        // A failed Groups page retains its cursor. The existing poll deadline
        // wakes it, while already received channels and bindings may advance.
        self.supported
            && (!self.pending.is_empty()
                || (self.after.is_some() && now >= self.poll_at)
                || self.binding.has_more())
    }
}

// A position in the visible ID order, never a grant. Only the current
// group's continuation may carry a device cursor across turns.
enum BindingRotation {
    First,
    Resume(ConversationId, Option<String>),
    After(ConversationId),
}

impl BindingRotation {
    fn has_more(&self) -> bool {
        matches!(self, Self::Resume(_, Some(_)))
    }

    fn select(
        &self,
        ids: &[ConversationId],
        mut eligible: impl FnMut(ConversationId) -> Result<bool, LogError>,
    ) -> Result<Option<(ConversationId, Option<String>)>, LogError> {
        let start = match self {
            Self::First => 0,
            Self::Resume(id, _) => ids.partition_point(|next| next.as_bytes() < id.as_bytes()),
            Self::After(id) => ids.partition_point(|next| next.as_bytes() <= id.as_bytes()),
        };
        for &id in ids[start..].iter().chain(&ids[..start]) {
            if eligible(id)? {
                let after = match self {
                    Self::Resume(previous, after) if *previous == id => after.clone(),
                    _ => None,
                };
                return Ok(Some((id, after)));
            }
        }
        Ok(None)
    }
}

// A scheduling hint for one rotation. No document bodies, authority or
// completion evidence survive here. An interrupted turn drops the hint.
struct LocalRotation {
    input: [u8; 32],
    expires: Instant,
    remaining: usize,
    ids: Vec<ConversationId>,
}

// Participant endpoints wake candidate selection. Only the routes of admitted
// capabilities participate in successful inventory and group comparisons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MaintenanceInput {
    candidates: [u8; 32],
    inventory: [u8; 32],
}

#[derive(Default)]
pub(super) struct ChannelAccountMaintenance {
    #[cfg(test)]
    projection_reads: usize,
    #[cfg(test)]
    eligibility_reads: usize,
    #[cfg(test)]
    local_list_reads: usize,
    #[cfg(test)]
    distribution_reads: usize,
    input: Option<MaintenanceInput>,
    observed_input: Option<MaintenanceInput>,
    run_at: Option<Instant>,
    settled: BTreeMap<[u8; 32], ([u8; 32], Option<Instant>)>,
    peers: BTreeMap<String, Capability>,
    peer_cursor: usize,
    channel_cursor: usize,
    local_rotation: Option<LocalRotation>,
    refresh_after: BTreeMap<([u8; 32], [u8; 32]), Instant>,
}
#[derive(Default)]
struct MaintenanceCommit {
    fanout: Option<Vec<PublicIdentity>>,
    settled_on_input: bool,
}

impl ChannelAccountMaintenance {
    fn participant_endpoints(peer: &PeerRecord) -> Vec<SocketAddr> {
        let mut routes: Vec<_> = peer
            .routes
            .iter()
            .map(|route| route.addr)
            .chain([peer.addr])
            .collect();
        routes.sort_unstable();
        routes.dedup();
        routes
    }

    pub(super) fn deadline(&self) -> Instant {
        self.run_at.unwrap_or_else(Instant::now)
    }

    // Scheduling evidence only: admitted work still checks current signed
    // authority, privacy and source fences. Capture before work, so mutations
    // during a turn cannot be acknowledged by that turn's completion.
    // Watch generations and last-seen timestamps are deliberately excluded.
    async fn input(&self, node: &Arc<Node>) -> Result<MaintenanceInput, LogError> {
        self.input_from_revision(node, node.observe_account_channel_revision().await?)
    }

    fn input_from_revision(
        &self,
        node: &Node,
        revision: [u8; 32],
    ) -> Result<MaintenanceInput, LogError> {
        use sha2::{Digest, Sha256};
        let consent = node
            .channel_migration
            .lock()
            .expect("channel migration lock")
            .record
            .roots
            .clone();
        let mut routes: Vec<_> = node
            .roster
            .lock()
            .expect("roster lock")
            .peer_records()
            .map(|peer| {
                // A live office shadows a cached participant of the same ID,
                // but account_maintenance_peers never dials the office.
                (
                    peer.public.clone(),
                    peer.account_id.clone(),
                    (!peer.post_office).then(|| Self::participant_endpoints(peer)),
                )
            })
            .collect();
        routes.sort_unstable_by_key(|peer| (peer.0.ed25519_pub, peer.0.x25519_pub));
        // Raw cached hints grant nothing. Calling routing_peers here would
        // evaluate shared-group authority before the producer gate.
        let cached = node
            .privacy
            .state
            .read()
            .expect("privacy state lock")
            .as_ref()
            .map(|state| state.routes.scheduling_digest())
            .unwrap_or_default();
        let candidates = bincode::serialize(&(routes, cached))
            .map_err(|error| LogError::Serialization(error.to_string()))?;
        let capabilities: Vec<_> = self
            .peers
            .iter()
            .map(|(id, value)| {
                (
                    id,
                    &value.public,
                    &value.routes,
                    value.generation,
                    value.supported,
                    value.supported && Instant::now() < value.probe_at,
                    &value.proof,
                    &value.account_hint,
                )
            })
            .collect();
        let bytes = bincode::serialize(&(
            revision,
            consent,
            capabilities,
            node.sibling_availability_revision(),
        ))
        .map_err(|error| LogError::Serialization(error.to_string()))?;
        Ok(MaintenanceInput {
            candidates: Sha256::digest(candidates).into(),
            inventory: Sha256::digest(bytes).into(),
        })
    }

    fn next_deadline(&self, own_account: &str) -> Instant {
        let now = Instant::now();
        let mut deadline = now + REFRESH;
        for value in self.peers.values() {
            deadline = deadline.min(value.probe_at);
            if value.supported {
                deadline = deadline.min(value.binding_poll_at);
                if value.account_hint.as_deref() == Some(own_account) {
                    deadline = deadline.min(value.poll_at);
                }
                if value.has_ready_continuation(now) {
                    deadline = deadline.min(now + Duration::from_secs(3));
                }
            }
        }
        for (_, at) in self.settled.values() {
            if let Some(at) = at {
                deadline = deadline.min(*at);
            }
        }
        deadline.max(now + Duration::from_secs(3))
    }

    fn capability(&mut self, peer: &PeerRecord, generation: u64) -> &mut Capability {
        let routes = Self::participant_endpoints(peer);
        let key = peer.public.user_id();
        if !self.peers.contains_key(&key) && self.peers.len() >= MAX_PEERS {
            self.peers.pop_first();
        }
        let value = self.peers.entry(key).or_insert_with(|| Capability {
            public: peer.public.clone(),
            routes: routes.clone(),
            generation,
            supported: false,
            proof: None,
            account_hint: peer.account_id.clone(),
            probe_at: Instant::now(),
            poll_at: Instant::now(),
            poll_failed: false,
            after: None,
            pending: VecDeque::new(),
            binding_poll_at: Instant::now(),
            binding_failed: false,
            binding: BindingRotation::First,
            binding_turn: true,
        });
        if value.public != peer.public
            || value.routes != routes
            || value.generation != generation
            || value.account_hint != peer.account_id
        {
            *value = Capability {
                public: peer.public.clone(),
                routes,
                generation,
                supported: false,
                proof: None,
                account_hint: peer.account_id.clone(),
                probe_at: Instant::now(),
                poll_at: Instant::now(),
                poll_failed: false,
                after: None,
                pending: VecDeque::new(),
                binding_poll_at: Instant::now(),
                binding_failed: false,
                binding: BindingRotation::First,
                binding_turn: true,
            };
        }
        value
    }
    fn supports(&self, public: &PublicIdentity, generation: u64) -> bool {
        self.peers.get(&public.user_id()).is_some_and(|value| {
            value.public == *public
                && value.supported
                && value.generation == generation
                && Instant::now() < value.probe_at
        })
    }
}
impl Node {
    /// Explicit kept-source consent for a new account commitment over existing legacy groups.
    pub fn authorize_legacy_channel_migration_if(
        &self,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let mut committed = false;
        authorize(&mut || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            let roots =
                self.listed_channel_ids()?
                    .into_iter()
                    .try_fold(Vec::new(), |mut roots, id| {
                        if let Some(root) = self.legacy_owner_root(id)? {
                            roots.push((id, root));
                        }
                        Ok::<_, LogError>(roots)
                    })?;
            self.channel_migration
                .lock()
                .expect("channel migration lock")
                .authorize(roots)?;
            committed = true;
            Ok(())
        })?;
        if !committed {
            return Err(NodeError::Authorization(
                "channel migration consent was not authorized".into(),
            ));
        }
        self.channel_recovery_notify.notify_one();
        self.note_ui_change();
        Ok(())
    }
    pub(super) fn record_channel_owner_origin(
        &self,
        channel: ConversationId,
    ) -> Result<(), NodeError> {
        if let Some(root) = self.legacy_owner_root(channel)? {
            self.channel_migration
                .lock()
                .expect("channel migration lock")
                .authorize(vec![(channel, root)])?;
        }
        Ok(())
    }
    fn legacy_owner_root(
        &self,
        channel: ConversationId,
    ) -> Result<Option<crate::eventlog::EventId>, LogError> {
        let projection = self.account_group_projection(channel)?;
        if projection.authority.current_event().is_some()
            || projection
                .state
                .as_ref()
                .is_none_or(|state| state.is_dissolved() || state.owner() != self.user_id())
        {
            return Ok(None);
        }
        Ok(projection
            .accepted
            .iter()
            .find(|member| member.public == self.identity.public())
            .map(|member| member.membership_event))
    }
    /// One peer turn and one local channel turn; the existing recovery task owns all state.
    pub(super) async fn maintain_account_channels_after_wake(
        self: &Arc<Self>,
        work: &mut ChannelAccountMaintenance,
        timed_recovery: bool,
    ) {
        // An incomplete cycle is not a successful acknowledgment, but its
        // unchanged notifications must still respect the owner's retry wait.
        // Explicit drivers and event-only recovery have no timer to advance
        // retained work, so their existing progress contract stays independent.
        if timed_recovery && work.observed_input.is_some() && Instant::now() < work.deadline() {
            let input = self
                .observe_account_channel_wake_revision()
                .await
                .and_then(|revision| work.input_from_revision(self, revision));
            // The serial repair owner may have been busy past the deadline.
            // Due turns and completion checks always use the full observation.
            if let Ok(selected) = input
                && Instant::now() < work.deadline()
            {
                if Some(selected) == work.observed_input {
                    return;
                }
                // No work or wait separates the early check from admission.
                // The completion check below still takes a fresh observation.
                // Even an unfinished cycle can have an outstanding retry.
                // Qualify changed routes without spending that retry early.
                let parked = work.observed_input;
                self.maintain_selected_account_channels(work, Some(selected), parked)
                    .await;
                return;
            }
        }
        self.maintain_account_channels(work).await;
    }

    pub(super) async fn maintain_account_channels(
        self: &Arc<Self>,
        work: &mut ChannelAccountMaintenance,
    ) {
        let selected_input = work.input(self).await.ok();
        // Explicit and event-only turns must advance unfinished work.
        let settled = work.input;
        self.maintain_selected_account_channels(work, selected_input, settled)
            .await;
    }

    async fn maintain_selected_account_channels(
        self: &Arc<Self>,
        work: &mut ChannelAccountMaintenance,
        selected_input: Option<MaintenanceInput>,
        parked: Option<MaintenanceInput>,
    ) {
        if selected_input.is_some()
            && work.input == selected_input
            && Instant::now() < work.deadline()
        {
            return;
        }
        // New semantic inputs invalidate successful inventory comparisons, but
        // ordinary notifications and independent changes never erase failures.
        if let (Some(previous), Some(selected)) = (work.observed_input, selected_input)
            && previous.inventory != selected.inventory
        {
            let now = Instant::now();
            for value in work.peers.values_mut().filter(|value| value.supported) {
                if !value.poll_failed {
                    value.poll_at = now;
                }
                if !value.binding_failed {
                    value.binding_poll_at = now;
                }
            }
        }
        if selected_input.is_some() {
            work.observed_input = selected_input;
        }
        // Capture before work. Mutations during this turn remain dirty.
        let result: Result<(), NodeError> = async {
            #[cfg(test)]
            {
                work.eligibility_reads += 1;
            }
            let mut peers = self.account_maintenance_peers()?;
            work.peers
                .retain(|_, value| peers.iter().any(|peer| peer.public == value.public));
            peers.sort_unstable_by_key(|peer| peer.public.user_id());
            // Seed only cheap bounded metadata for every admitted candidate;
            // an unvisited new peer must retain its initial probe deadline.
            let generation = self.privacy.generation.load(Ordering::Acquire);
            for peer in &peers {
                work.capability(peer, generation);
            }
            // Verify both observations after eligibility, including peer
            // removal and endpoint replacement. A route-only wake may keep
            // the original deadline, but must never postpone a due turn.
            if let (Some(previous), Some(selected)) = (parked, selected_input)
                && previous.inventory == selected.inventory
                && peers.len() <= MAX_PEERS
                && Instant::now() < work.deadline()
                && work.input(self).await.ok() == Some(selected)
                && Instant::now() < work.deadline()
            {
                // The new routes were observed, but the group skipped by
                // this wake still owns its original deadline and cursor.
                if work.input.is_some() {
                    work.input = Some(selected);
                }
                return Ok(());
            }
            if !peers.is_empty() {
                let peer = &peers[work.peer_cursor % peers.len()];
                work.peer_cursor = work.peer_cursor.wrapping_add(1);
                let value = work.capability(peer, self.privacy.generation.load(Ordering::Acquire));
                if Instant::now() >= value.probe_at {
                    value.proof = self
                        .query_account_groups_verified(peer, AccountGroupRequest::Capability)
                        .await
                        .and_then(|(response, proof)| {
                            (matches!(
                                response,
                                AccountGroupResponse::Capability { version: 1, .. }
                            ) && peer.account_id.is_some()
                                && proof.account_id() == peer.account_id
                                && !proof.post_office)
                                .then_some(proof)
                        });
                    value.supported = value.proof.is_some();
                    value.probe_at = Instant::now() + if value.supported { REFRESH } else { RETRY };
                } else if value.supported && self.pull_group_binding_page(peer, value).await? {
                    // A relay page consumes this peer turn; sibling route recovery
                    // remains independent and resumes on its next selected turn.
                } else if value.supported
                    && peer.account_id.as_deref() == Some(self.account_id().as_str())
                {
                    if value.pending.is_empty() && Instant::now() >= value.poll_at {
                        if let Some(AccountGroupResponse::Groups { channels, next }) = self
                            .query_account_groups(
                                peer,
                                AccountGroupRequest::Groups {
                                    account_id: self.account_id(),
                                    after: value.after,
                                },
                            )
                            .await
                        {
                            value.poll_failed = false;
                            value.pending = channels.into();
                            value.after = next;
                            value.poll_at = Instant::now()
                                + if next.is_some() {
                                    Duration::ZERO
                                } else {
                                    REFRESH
                                };
                        } else {
                            value.poll_failed = true;
                            value.poll_at = Instant::now() + RETRY;
                        }
                    }
                    let generation = value.generation;
                    if let Some(channel) = value.pending.pop_front() {
                        let pulled = tokio::time::timeout(Duration::from_secs(15), async {
                            let mut connection =
                                self.privacy_sync_dial(peer.addr, &peer.public).await.ok()?;
                            let store = self.pull_sync_store(connection.peer_identity());
                            let _reception = self.request_reception_scope(&store, &connection)?;
                            for tick in 0..4 {
                                let round = super::session::request_sync_turn_paged(
                                    &mut connection,
                                    &store,
                                    channel,
                                )
                                .await;
                                let received = self.dispatch_received_sync_work(&store);
                                let outcome = round.ok()?;
                                if !outcome.complete && !outcome.limited && tick + 1 < 4 {
                                    tokio::time::sleep(Duration::from_millis(500)).await;
                                    continue;
                                }
                                self.recycle_sync_channel(connection);
                                if outcome.limited {
                                    // Discovery's normal refresh (or changed input)
                                    // retries limited histories without a hot queue.
                                    return Some(false);
                                }
                                if !outcome.complete {
                                    return None;
                                }
                                if !received {
                                    self.process_channel(channel);
                                }
                                return Some(true);
                            }
                            None
                        })
                        .await;
                        let maintained = self.maintain_one_account_channel(channel, work).await;
                        if !matches!(pulled, Ok(Some(false)))
                            && (!matches!(pulled, Ok(Some(true))) || !maintained)
                            && let Some(value) = work.peers.get_mut(&peer.public.user_id())
                            && value.generation == generation
                        {
                            // This bounded inventory slot remains work until its
                            // signed controls are ready, even before list_channels
                            // can expose the newly recovered group.
                            value.pending.push_back(channel);
                        }
                    }
                }
            }
            let selected_inventory = selected_input.map(|input| input.inventory);
            let rotation = work.local_rotation.take().filter(|hint| {
                if Some(hint.input) != selected_inventory || Instant::now() >= hint.expires {
                    return false;
                }
                // Imported and temporary groups need their live visibility check.
                let id = hint.ids[work.channel_cursor % hint.ids.len()];
                !super::temporary::marked(id)
                    && self
                        .channels
                        .lock()
                        .expect("channels mutex")
                        .state(&id)
                        .is_some()
            });
            let reused = rotation.is_some();
            let (ids, remaining, expires) = match rotation {
                Some(hint) => (hint.ids, hint.remaining - 1, hint.expires),
                None => {
                    let ids = self.maintenance_channel_ids(work)?;
                    let remaining = ids.len().saturating_sub(1);
                    (ids, remaining, Instant::now() + Duration::from_secs(30))
                }
            };
            let mut cycle_complete = ids.is_empty();
            if !ids.is_empty() {
                let channel = ids[work.channel_cursor % ids.len()];
                work.channel_cursor = work.channel_cursor.wrapping_add(1);
                let ready = self.maintain_one_account_channel(channel, work).await;
                let completed_input = work.input(self).await.ok().map(|input| input.inventory);
                let now = Instant::now();
                cycle_complete = ready
                    && completed_input.is_some()
                    && ids.iter().all(|id| {
                        work.settled
                            .get(id.as_bytes())
                            .is_some_and(|(input, until)| {
                                Some(*input) == completed_input
                                    && until.is_none_or(|until| until > now)
                            })
                    });
                if cycle_complete && reused {
                    // The digest alone does not prove durable inventory readability.
                    cycle_complete = self.maintenance_channel_ids(work)? == ids;
                } else if !cycle_complete
                    && remaining > 0
                    && ids.len() <= MAX_MIGRATIONS
                    && let Some(input) = selected_inventory
                    && completed_input == Some(input)
                    && now < expires
                {
                    work.local_rotation = Some(LocalRotation {
                        input,
                        expires,
                        remaining,
                        ids,
                    });
                }
            }

            work.run_at = Some(
                if cycle_complete
                    && selected_input.is_some()
                    && work.input(self).await.ok() == selected_input
                    && !work
                        .peers
                        .values()
                        .any(|peer| peer.has_ready_continuation(Instant::now()))
                {
                    work.input = selected_input;
                    work.next_deadline(&self.account_id())
                } else {
                    work.input = None;
                    Instant::now() + Duration::from_secs(3)
                },
            );
            Ok(())
        }
        .await;
        if let Err(error) = result {
            work.input = None;
            work.run_at = Some(Instant::now() + Duration::from_secs(3));
            log::warn!("maintain_account_channels deferred after storage failure: {error}");
        }
    }
    fn maintenance_channel_ids(
        &self,
        work: &mut ChannelAccountMaintenance,
    ) -> Result<Vec<ConversationId>, NodeError> {
        #[cfg(test)]
        {
            work.local_list_reads += 1;
        }
        let ids = self.listed_channel_ids()?;
        work.settled
            .retain(|id, _| ids.binary_search_by(|item| item.as_bytes().cmp(id)).is_ok());
        Ok(ids)
    }

    async fn pull_group_binding_page(
        &self,
        peer: &PeerRecord,
        work: &mut Capability,
    ) -> Result<bool, NodeError> {
        if !work.binding_turn {
            work.binding_turn = true;
            return Ok(false);
        }
        if Instant::now() < work.binding_poll_at {
            return Ok(false);
        }
        let Some(proof) = work.proof.as_ref() else {
            return Ok(false);
        };
        let Some((channel, requested_after)) =
            work.binding.select(&self.listed_channel_ids()?, |id| {
                self.binding_transition_group_member(id, &peer.public, proof)
            })?
        else {
            work.binding_failed = false;
            work.binding_poll_at = Instant::now() + REFRESH;
            work.binding = BindingRotation::First;
            return Ok(false);
        };
        work.binding_turn = false;
        match self
            .query_account_groups(
                peer,
                AccountGroupRequest::BindingTransitions {
                    channel,
                    after: requested_after.clone(),
                },
            )
            .await
        {
            Some(AccountGroupResponse::BindingTransitions { patches, next })
                if patches.iter().all(|patch| {
                    requested_after
                        .as_ref()
                        .is_none_or(|after| patch.announce.public().user_id() > *after)
                }) =>
            {
                work.binding_failed = false;
                for patch in patches {
                    let _ = self.apply_relayed_account_transition(&patch, channel);
                }
                if next.is_some() {
                    work.binding = BindingRotation::Resume(channel, next);
                } else {
                    work.binding = BindingRotation::After(channel);
                    work.binding_poll_at = Instant::now() + REFRESH;
                }
            }
            _ => {
                // Older Capability1 peers may close on the additive request.
                // Keep their existing group migration and route support enabled.
                work.binding = BindingRotation::Resume(channel, None);
                work.binding_failed = true;
                work.binding_poll_at = Instant::now() + RETRY;
            }
        }
        Ok(true)
    }
    async fn maintain_one_account_channel(
        self: &Arc<Self>,
        channel: ConversationId,
        work: &mut ChannelAccountMaintenance,
    ) -> bool {
        #[cfg(test)]
        {
            let hook = self
                .account_channel_maintenance_test_hook
                .lock()
                .unwrap()
                .clone();
            if let Some(hook) = hook
                && !hook(channel)
            {
                // Defer only this mutation. The same recovery task must still
                // prepare metadata and service its other channel work.
                return false;
            }
        }
        let selected_input = work.input(self).await.ok().map(|input| input.inventory);
        if let Some(input) = selected_input
            && work
                .settled
                .get(channel.as_bytes())
                .is_some_and(|(previous, until)| {
                    *previous == input && until.is_none_or(|until| Instant::now() < until)
                })
        {
            return true;
        }
        let policy = self.privacy.gate.read().await;
        let result = {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            self.commit_account_maintenance_with_budget(
                channel,
                work,
                &mut crate::eventlog::sync::network::PreparationBudget::default(),
            )
        };
        drop(policy);
        if let Ok(commit) = &result
            && let Some(input) = selected_input
        {
            let now = Instant::now();
            let until = work
                .refresh_after
                .iter()
                .filter(|((id, _), at)| *id == *channel.as_bytes() && **at > now)
                .map(|(_, at)| *at)
                .min()
                .or_else(|| (!commit.settled_on_input).then_some(now + REFRESH));
            if work.settled.len() >= MAX_MIGRATIONS
                && !work.settled.contains_key(channel.as_bytes())
            {
                work.settled.pop_first();
            }
            work.settled.insert(*channel.as_bytes(), (input, until));
        }
        match result.map(|commit| commit.fanout) {
            Ok(Some(members)) => {
                self.distribute_channel(channel, &members).await;
                true
            }
            Ok(None) => true,
            Err(NodeError::Log(LogError::StaleCursor)) => false,
            Err(error) => {
                log::warn!("account channel maintenance deferred: {error}");
                false
            }
        }
    }
    #[cfg(test)]
    fn commit_account_maintenance(
        &self,
        channel: ConversationId,
        work: &mut ChannelAccountMaintenance,
    ) -> Result<Option<Vec<PublicIdentity>>, NodeError> {
        self.commit_account_maintenance_with_budget(
            channel,
            work,
            &mut crate::eventlog::sync::network::PreparationBudget::default(),
        )
        .map(|commit| commit.fanout)
    }
    fn commit_account_maintenance_with_budget(
        &self,
        channel: ConversationId,
        work: &mut ChannelAccountMaintenance,
        preparation: &mut crate::eventlog::sync::network::PreparationBudget,
    ) -> Result<MaintenanceCommit, NodeError> {
        // Reuse one bounded admission allowance for the selected channel and
        // every locally appended control tail. Pending before any append remains
        // retryable; an accepted control retains its explicit fanout outcome.
        self.prepare_channel_admission(channel, preparation)?;
        let own = self.own_group_proof();
        let me = self.identity.public();
        #[cfg(test)]
        {
            work.projection_reads += 1;
        }
        let mut projection = self.account_group_projection(channel)?;
        let Some(state) = projection.state.as_ref() else {
            return Ok(MaintenanceCommit::default());
        };
        if state.is_dissolved() {
            return Ok(MaintenanceCommit::default());
        }
        let mut changed = false;
        if projection.authority.current_event().is_none() {
            if state.owner() != self.user_id() || !projection.invited.is_empty() {
                return Ok(MaintenanceCommit::default());
            }
            let Some(root) = projection
                .accepted
                .iter()
                .find(|member| member.public == me)
                .map(|member| member.membership_event)
            else {
                return Ok(MaintenanceCommit::default());
            };
            if !self
                .channel_migration
                .lock()
                .expect("channel migration lock")
                .permits(channel, root)
            {
                return Ok(MaintenanceCommit::default());
            }
            let routing = self.routing_peers();
            let mut bindings = Vec::new();
            let mut grants = BTreeMap::new();
            for member in projection
                .accepted
                .iter()
                .filter(|member| state.is_accepted_member(&member.public.user_id()))
            {
                let proof = if member.public == me {
                    Some(own.clone())
                } else {
                    let peer = routing.iter().find(|peer| peer.public == member.public);
                    let cached = work.peers.get(&member.public.user_id());
                    if !work.supports(
                        &member.public,
                        self.privacy.generation.load(Ordering::Acquire),
                    ) || peer.is_some_and(|peer| {
                        cached.is_none_or(|cached| cached.account_hint != peer.account_id)
                    }) {
                        return Ok(MaintenanceCommit::default());
                    }
                    cached.and_then(|cached| cached.proof.clone())
                };
                let Some(proof) = proof.filter(|proof| {
                    proof.valid_presence() && !proof.post_office && proof.public() == member.public
                }) else {
                    return Ok(MaintenanceCommit::default());
                };
                let Some(cert) = proof.account_cert.as_ref() else {
                    return Ok(MaintenanceCommit::default());
                };
                grants
                    .entry(cert.account_ed25519_pub)
                    .or_insert_with(|| AccountGrant {
                        incarnation: {
                            let mut bytes = [0; 16];
                            rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut bytes);
                            bytes
                        },
                        pending: false,
                        original: proof.clone(),
                        membership_event: member.membership_event,
                        acceptance_event: member.acceptance_event,
                    });
                bindings.push(proof);
            }
            let control = AccountAuthorityControl {
                version: 1,
                account_signature: Vec::new(),
                previous: None,
                issuer: own.clone(),
                owner_account: self.account.public().ed25519_pub,
                grants: grants.into_values().collect(),
                revoked: Vec::new(),
                legacy_bindings: bindings,
            };
            let payload = control.signed_encode(channel, &self.account);
            if payload.len() > MAX_AUTHORITY_BYTES {
                return Ok(MaintenanceCommit::default());
            }
            self.append_event(channel, EventKind::ChannelAccountAuthority, payload)?;
            match self.prepare_channel_admission(channel, preparation) {
                Ok(()) => {}
                Err(LogError::StaleCursor) => {
                    // The control is already durable. Hand its recipients to
                    // the existing async fanout, which finishes selected
                    // preparation after releasing membership/privacy guards.
                    return Ok(MaintenanceCommit {
                        fanout: projection
                            .state
                            .as_ref()
                            .map(|state| state.members().to_vec()),
                        ..Default::default()
                    });
                }
                Err(error) => return Err(error.into()),
            }
            projection = self.account_group_projection(channel)?;
            changed = true;
        }
        let Some(authority) = projection.authority.current_event() else {
            return Ok(MaintenanceCommit::default());
        };
        let state = projection
            .state
            .as_ref()
            .expect("authority has channel state");
        if !state.is_member(&self.user_id()) {
            let Some(grant) = projection
                .authority
                .account_grant(&self.account.public().ed25519_pub)
                .and_then(AccountGrant::id)
            else {
                return Ok(MaintenanceCommit::default());
            };
            let control = DeviceControl::Inherit {
                authority,
                grant,
                device: own,
                account_signature: self
                    .account
                    .sign(&inheritance_account_message(channel, authority, grant, &me))
                    .to_vec(),
            };
            self.append_event(
                channel,
                EventKind::ChannelDeviceInheritance,
                control.encode(),
            )?;
            match self.prepare_channel_admission(channel, preparation) {
                Ok(()) => {}
                Err(LogError::StaleCursor) => {
                    // The control is already durable. Hand its recipients to
                    // the existing async fanout, which finishes selected
                    // preparation after releasing membership/privacy guards.
                    return Ok(MaintenanceCommit {
                        fanout: projection
                            .state
                            .as_ref()
                            .map(|state| state.members().to_vec()),
                        ..Default::default()
                    });
                }
                Err(error) => return Err(error.into()),
            }
            projection = self.account_group_projection(channel)?;
            if !projection
                .state
                .as_ref()
                .is_some_and(|state| state.is_member(&self.user_id()))
            {
                return Ok(MaintenanceCommit::default());
            }
            changed = true;
        }
        // An inherited genuine account invitation remains pending until accepted.
        // Derive repair from durable authority/sender state so a budget yield
        // after inheritance cannot permanently skip sender installation.
        let state = projection
            .state
            .as_ref()
            .expect("authority has channel state");
        if state.is_accepted_member(&self.user_id())
            && projection
                .authority
                .inherited_device_proofs()
                .into_iter()
                .any(|(_, _, proof)| proof.public() == me)
            && self
                .channel_senders
                .lock()
                .expect("sender store lock")
                .current(&channel, state.epoch())?
                .is_none()
        {
            self.commit_my_sender_key(channel, state.members())?;
            match self.prepare_channel_admission(channel, preparation) {
                Ok(()) => {}
                Err(LogError::StaleCursor) => {
                    // The control is already durable. Hand its recipients to
                    // the existing async fanout, which finishes selected
                    // preparation after releasing membership/privacy guards.
                    return Ok(MaintenanceCommit {
                        fanout: projection
                            .state
                            .as_ref()
                            .map(|state| state.members().to_vec()),
                        ..Default::default()
                    });
                }
                Err(error) => return Err(error.into()),
            }
            projection = self.account_group_projection(channel)?;
            changed = true;
        }
        if self.share_account_receive_keys(channel, &projection, work, preparation)? {
            changed = true;
        }
        // A current account group without inherited devices has no sender
        // repair or key-sharing deadline. Its stamped inputs still expire on
        // source, policy or device changes, including during sparse repair.
        let settled_on_input =
            !changed && projection.authority.inherited_device_proofs().is_empty();
        Ok(MaintenanceCommit {
            fanout: changed
                .then(|| projection.state.map(|state| state.members().to_vec()))
                .flatten(),
            settled_on_input,
        })
    }
    fn share_account_receive_keys(
        &self,
        channel: ConversationId,
        projection: &super::channel::ChannelMembershipProjection,
        work: &mut ChannelAccountMaintenance,
        preparation: &mut crate::eventlog::sync::network::PreparationBudget,
    ) -> Result<bool, NodeError> {
        let Some(state) = projection.state.as_ref().filter(|state| {
            state.is_accepted_member(&self.user_id())
                && state.member_account_id(&self.user_id()) == Some(self.account_id().as_str())
        }) else {
            return Ok(false);
        };
        let Some(authority) = projection.authority.current_event() else {
            return Ok(false);
        };
        if projection
            .authority
            .grant_for_device(&self.identity.public(), &self.own_group_proof())
            .is_none()
        {
            return Ok(false);
        }
        let mut recipients = Vec::new();
        for (grant, inheritance, proof) in projection.authority.inherited_device_proofs() {
            if proof.public() != self.identity.public()
                && proof.account_id().as_deref() == Some(self.account_id().as_str())
                && state.is_accepted_member(&proof.user_id)
                && projection.is_authorized(inheritance)?
            {
                recipients.push((grant, inheritance, proof));
            }
        }
        if recipients.is_empty() {
            return Ok(false);
        }
        let source = self
            .channel_checkpoints
            .source_binding(channel)?
            .ok_or(LogError::StaleCursor)?;
        let mut snapshots = Vec::new();
        for member in state
            .members()
            .iter()
            .filter(|member| state.is_accepted_member(&member.user_id()))
        {
            #[cfg(test)]
            {
                work.distribution_reads += 1;
            }
            let distribution = if member.user_id() == self.user_id() {
                self.channel_senders
                    .lock()
                    .expect("sender store lock")
                    .current(&channel, state.epoch())?
                    .map(zeroize::Zeroizing::new)
                    .map(|bytes| {
                        crate::channel::sender_key::SenderKey::deserialize(&bytes)
                            .map(|sender| sender.distribution())
                            .ok_or_else(|| {
                                LogError::CorruptFile("invalid current channel sender".into())
                            })
                    })
                    .transpose()?
            } else {
                self.channel_checkpoints.receiver_distribution(
                    &source,
                    &member.user_id(),
                    state.epoch(),
                )?
            };
            if let Some(distribution) = distribution {
                snapshots.push(ReceiveDistribution {
                    author: member.clone(),
                    epoch: state.epoch(),
                    distribution,
                });
            }
        }
        let mut selected = None;
        for (grant, inheritance, proof) in recipients {
            let recipient = proof.public();
            let shipped = self
                .channel_checkpoints
                .shipped_distributions(&source, state, grant, &recipient)?;
            let key = (*channel.as_bytes(), recipient.ed25519_pub);
            let refresh = work
                .refresh_after
                .get(&key)
                .is_none_or(|deadline| Instant::now() >= *deadline);
            if snapshots
                .iter()
                .any(|value| snapshot_needed(value, &recipient, &shipped, refresh))
            {
                selected = Some((inheritance, grant, recipient, shipped, refresh));
                break;
            }
        }
        self.channel_checkpoints.check_source(&source)?;
        let Some((inheritance, grant, recipient, shipped, refresh)) = selected else {
            return Ok(false);
        };
        let values: Vec<_> = snapshots
            .into_iter()
            .filter(|value| {
                value.epoch == state.epoch()
                    && snapshot_needed(value, &recipient, &shipped, refresh)
            })
            .collect();
        let mut changed = false;
        let mut source = source;
        for chunk in values.chunks(64).take(4) {
            let Some(bytes) = ReceiveDistribution::encode_batch(chunk) else {
                continue;
            };
            let bytes = zeroize::Zeroizing::new(bytes);
            let sealed = crate::dm::seal(&self.identity, &recipient.x25519_pub, &bytes)
                .map_err(|_| NodeError::Channel("receive-key sealing failed".into()))?;
            let control = DeviceControl::ReceiveKeys {
                authority,
                inheritance,
                grant,
                recipient: recipient.clone(),
                epoch: state.epoch(),
                authors: chunk.iter().map(|item| item.author.clone()).collect(),
                positions: chunk.iter().map(|item| item.distribution.n).collect(),
                sealed,
            };
            self.append_channel_control_from_source(
                &source,
                EventKind::ChannelDeviceInheritance,
                control.encode(),
            )?;
            changed = true;
            match self.prepare_channel_admission(channel, preparation) {
                Ok(()) => {}
                Err(LogError::StaleCursor) => return Ok(true),
                Err(error) => return Err(error.into()),
            }
            let next = self.account_group_projection(channel)?;
            if !grant_still_current(&next.authority, authority, grant)
                || !next.state.as_ref().is_some_and(|current| {
                    current.epoch() == state.epoch()
                        && current.is_accepted_member(&recipient.user_id())
                        && current.is_accepted_member(&self.user_id())
                })
            {
                break;
            }
            source = self
                .channel_checkpoints
                .source_binding(channel)?
                .ok_or(LogError::StaleCursor)?;
        }
        if changed {
            let key = (*channel.as_bytes(), recipient.ed25519_pub);
            if work.refresh_after.len() >= MAX_PEERS && !work.refresh_after.contains_key(&key) {
                work.refresh_after.pop_first();
            }
            work.refresh_after
                .insert(key, Instant::now() + Duration::from_secs(30));
        }
        Ok(changed)
    }
}
fn grant_still_current(
    authority: &super::channel_account_authority::AccountAuthority,
    event: crate::eventlog::EventId,
    grant: super::channel_account_authority::AccountGrantId,
) -> bool {
    authority.current_event() == Some(event)
        && authority
            .grants()
            .iter()
            .any(|candidate| candidate.id() == Some(grant))
}

fn snapshot_needed(
    value: &ReceiveDistribution,
    recipient: &PublicIdentity,
    shipped: &BTreeMap<String, u32>,
    refresh: bool,
) -> bool {
    value.author != *recipient
        && shipped.get(&value.author.user_id()).is_none_or(|position| {
            refresh
                && value.distribution.n.saturating_sub(*position)
                    > crate::channel::sender_key::MAX_SKIP
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discovery::{Announce, Roster},
        identity::{account::Account, device::DeviceIdentity},
    };
    use std::sync::Arc;
    use std::{
        net::{IpAddr, Ipv4Addr, SocketAddr},
        sync::Mutex,
    };
    use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};

    #[tokio::test]
    async fn scheduling_input_waits_for_history_without_blocking_its_reactor() {
        use crate::node::test_support::IndependentPeerRuntime;
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let remote = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&remote, &account, "Peer", 47475);
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            account,
            &proof,
        );
        // Isolate the actual scheduling observation on one reactor. The separate
        // full-host SessionReady regression retains real background services.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let owner = IndependentPeerRuntime::start(node.clone(), listener).await;
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (held, held_rx) = tokio::sync::oneshot::channel();
        let held_node = node.clone();
        let holder = node.runtime_work.admit().unwrap().spawn_blocking(move || {
            let _log = held_node.log.lock().unwrap();
            held.send(()).unwrap();
            let _ = released.recv();
        });
        held_rx.await.unwrap();
        let (entered, entered_rx) = tokio::sync::oneshot::channel();
        let observed_node = node.clone();
        let observation = owner.runtime_handle().spawn(async move {
            entered.send(()).unwrap();
            ChannelAccountMaintenance::default()
                .input(&observed_node)
                .await
        });
        entered_rx.await.unwrap();
        let mut reactor = owner.runtime_handle().spawn(async {});
        let progressed = tokio::time::timeout(Duration::from_secs(1), &mut reactor)
            .await
            .is_ok();
        drop(release);
        drop(holder.await.unwrap());
        let observed = observation.await.unwrap().unwrap();
        if !progressed {
            reactor.await.unwrap();
        }
        let expected = ChannelAccountMaintenance::default()
            .input(&node)
            .await
            .unwrap();
        owner.stop().await;
        assert!(node.observe_account_channel_revision().await.is_err());
        assert_eq!(
            observed, expected,
            "observation must retain its exact inputs"
        );
        assert!(progressed, "history observation must not block its reactor");
    }

    struct Group {
        _dir: tempfile::TempDir,
        nodes: Vec<Arc<Node>>,
        servers: Vec<JoinHandle<()>>,
    }
    impl Drop for Group {
        fn drop(&mut self) {
            for server in &self.servers {
                server.abort();
            }
        }
    }
    impl Group {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let shared = Account::generate().secret_bytes();
            let mut nodes = Vec::new();
            let mut listeners = Vec::new();
            let mut addresses: Vec<SocketAddr> = Vec::new();
            for index in 0..4 {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
                addresses.push(listener.local_addr().unwrap());
                listeners.push(listener);
                let (dm, _) = mpsc::unbounded_channel();
                let (channel, _) = mpsc::unbounded_channel();
                let (file, _) = mpsc::unbounded_channel();
                let account = if index == 1 || index == 2 {
                    Account::from_secret_bytes(shared)
                } else {
                    Account::generate()
                };
                let node_dir = dir.path().join(index.to_string());
                std::fs::create_dir(&node_dir).unwrap();
                let node = Node::open_with_account(
                    DeviceIdentity::generate(),
                    account,
                    Arc::new(Mutex::new(Roster::default())),
                    dm,
                    channel,
                    file,
                    &node_dir.join("events.log"),
                    &node_dir.join("sent.log"),
                    "pw",
                )
                .unwrap();
                node.set_post_office_enabled(false);
                nodes.push(node);
            }
            for from in 0..4 {
                for to in 0..4 {
                    if from != to {
                        nodes[from].roster.lock().unwrap().update(
                            &Announce::new_with_account(
                                &nodes[to].identity,
                                &nodes[to].account,
                                "member",
                                addresses[to].port(),
                            ),
                            IpAddr::V4(Ipv4Addr::LOCALHOST),
                            &nodes[from].user_id(),
                        );
                    }
                }
            }
            for (owner, other) in [(&nodes[1], &nodes[2]), (&nodes[2], &nodes[1])] {
                owner
                    .account_devices
                    .lock()
                    .unwrap()
                    .insert(super::super::account_devices::AccountDevice {
                        public: other.identity.public(),
                        certificate: owner.account.certify(&other.identity.public().ed25519_pub),
                    })
                    .unwrap();
            }
            let servers = listeners
                .into_iter()
                .zip(&nodes)
                .map(|(listener, node)| {
                    let node = Arc::clone(node);
                    tokio::spawn(async move {
                        let mut connections = tokio::task::JoinSet::new();
                        loop {
                            let (stream, _) = listener.accept().await.unwrap();
                            let node = Arc::clone(&node);
                            connections.spawn(async move {
                                if let Ok(channel) = node.privacy_accept(stream).await {
                                    node.serve_connection(channel).await;
                                }
                            });
                            while connections.try_join_next().is_some() {}
                        }
                    })
                })
                .collect();
            Self {
                _dir: dir,
                nodes,
                servers,
            }
        }
    }

    #[tokio::test]
    async fn group_member_relays_account_transition_while_original_device_is_offline() {
        use crate::{
            discovery::visibility::DiscoveryVisibility,
            identity::account_transition::AccountBindingTransition,
        };
        let group = Group::new().await;
        let relay = &group.nodes[0];
        let moved = &group.nodes[1];
        let receiver = &group.nodes[3];
        let channel = relay
            .create_channel(
                "relay scope",
                vec![moved.identity.public(), receiver.identity.public()],
            )
            .await
            .unwrap();
        crate::node::test_support::complete_group_fanout(relay, channel, &[moved, receiver]).await;
        let members = [
            relay.identity.public(),
            moved.identity.public(),
            receiver.identity.public(),
        ];
        for _ in 0..40 {
            if receiver
                .account_group_projection(channel)
                .unwrap()
                .state
                .as_ref()
                .is_some_and(|state| {
                    members
                        .iter()
                        .all(|member| state.is_accepted_member(&member.user_id()))
                })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let old = Account::generate();
        let before = Announce::new_with_account(&moved.identity, &old, "Before linking", 1234);
        let after = moved.signed_announce("After linking", 1234);
        let transition =
            AccountBindingTransition::create(&old, &moved.account, &moved.identity, None);
        for index in [0, 3] {
            let node = &group.nodes[index];
            let port = group.nodes[(index + 1) % group.nodes.len()]
                .roster
                .lock()
                .unwrap()
                .get(&node.user_id())
                .unwrap()
                .addr
                .port();
            node.configure_privacy(
                &group._dir.path().join(index.to_string()),
                "pw",
                &node.signed_announce("member", port),
                Arc::new(DiscoveryVisibility::new(true)),
            )
            .unwrap();
            let mut guard = node.privacy.state.write().unwrap();
            let state = guard.as_mut().unwrap();
            state.proofs.record(&before).unwrap();
            if index == 0 {
                state
                    .proofs
                    .record_transition(&after, std::slice::from_ref(&transition))
                    .unwrap();
            }
        }
        // No connection to the changed device is possible during recovery.
        group.servers[1].abort();
        receiver
            .roster
            .lock()
            .unwrap()
            .forget(&moved.identity.public());
        assert!(
            receiver
                .privacy
                .state
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .proofs
                .accepts_binding(&before)
        );
        let relay_peer = receiver
            .roster
            .lock()
            .unwrap()
            .get(&relay.user_id())
            .unwrap()
            .clone();
        let response = receiver
            .query_account_groups(
                &relay_peer,
                AccountGroupRequest::BindingTransitions {
                    channel,
                    after: None,
                },
            )
            .await;
        let Some(AccountGroupResponse::BindingTransitions { patches, next }) = response else {
            panic!("an accepted member must receive the existing group's public transition page");
        };
        assert!(next.is_none());
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].announce.public(), moved.identity.public());
        // Group::new serves inbound sessions only. Finish the receiver's
        // retained membership cut before its maintenance owner evaluates it.
        receiver.await_channel_metadata(channel).await.unwrap();
        let mut work = ChannelAccountMaintenance::default();
        for _ in 0..8 {
            receiver.maintain_account_channels(&mut work).await;
            if receiver
                .privacy
                .state
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .proofs
                .accepts_binding(&after)
            {
                break;
            }
        }
        {
            let guard = receiver.privacy.state.read().unwrap();
            let proofs = &guard.as_ref().unwrap().proofs;
            assert!(proofs.accepts_binding(&after));
            assert!(!proofs.accepts_binding(&before));
        }
        assert!(
            receiver
                .roster
                .lock()
                .unwrap()
                .get(&moved.user_id())
                .is_none(),
            "relayed historical proof cannot invent online presence"
        );
        assert!(
            !relay
                .binding_transition_group_member(
                    channel,
                    &group.nodes[2].identity.public(),
                    &group.nodes[2].own_group_proof()
                )
                .unwrap(),
            "a certified sibling without accepted device membership cannot query another device's group"
        );
        let wrong_x = DeviceIdentity::from_secret_bytes(
            receiver.identity.secret_bytes().0,
            DeviceIdentity::generate().secret_bytes().1,
        );
        assert!(
            !relay
                .binding_transition_group_member(
                    channel,
                    &wrong_x.public(),
                    &Announce::new_with_account(&wrong_x, &receiver.account, "wrong X", 1234)
                )
                .unwrap()
        );
        assert!(
            !relay
                .binding_transition_group_member(
                    ConversationId::new([255; 32]),
                    &receiver.identity.public(),
                    &receiver.own_group_proof()
                )
                .unwrap()
        );
        group.servers[2].abort();
        relay
            .add_channel_member(channel, group.nodes[2].identity.public())
            .await
            .unwrap();
        let projection = relay.account_group_projection(channel).unwrap();
        let state = projection.state.unwrap();
        assert!(state.is_member(&group.nodes[2].user_id()));
        assert!(!state.is_accepted_member(&group.nodes[2].user_id()));
        assert!(
            !relay
                .binding_transition_group_member(
                    channel,
                    &group.nodes[2].identity.public(),
                    &group.nodes[2].own_group_proof()
                )
                .unwrap(),
            "pending invitation cannot authorize relay access"
        );
        relay
            .remove_channel_member(channel, &receiver.user_id())
            .await
            .unwrap();
        assert!(
            !relay
                .binding_transition_group_member(
                    channel,
                    &receiver.identity.public(),
                    &receiver.own_group_proof()
                )
                .unwrap(),
            "removed membership cannot retain relay access"
        );
    }

    #[tokio::test]
    async fn new_account_group_membership_and_ownership_inherit_over_certified_sibling_sync() {
        use crate::node::AccountGroupRole;
        let group = Group::new().await;
        let owner = &group.nodes[0];
        // The account resolver selects a stable available device, not the
        // fixture's arbitrary array index. Accept on that real invitation route.
        let (source, target) = if group.nodes[1].user_id() < group.nodes[2].user_id() {
            (&group.nodes[1], &group.nodes[2])
        } else {
            (&group.nodes[2], &group.nodes[1])
        };
        crate::node::test_support::trace_sync_failures(source, "inherit source");
        crate::node::test_support::trace_sync_failures(target, "inherit target");
        let member_group = owner
            .create_account_channel_invited_if(
                "Account membership",
                vec![source.account_id()],
                |commit| commit(),
            )
            .await
            .unwrap();
        crate::node::test_support::complete_group_fanout(owner, member_group, &[source]).await;
        source.accept_channel_invite(member_group).await.unwrap();
        assert_eq!(
            source.account_group_access(member_group).unwrap().role,
            AccountGroupRole::Member,
            "the exact source device must accept before sibling inheritance"
        );
        let owned_group = source
            .create_account_channel_invited_if(
                "Account ownership",
                vec![group.nodes[3].account_id()],
                |commit| commit(),
            )
            .await
            .unwrap();
        // Bare inbound servers do not run the source's directory publisher.
        // Publish its genuine accepted/owned cuts before sibling discovery.
        source
            .prepare_account_group_fanout(member_group)
            .await
            .unwrap();
        source
            .prepare_account_group_fanout(owned_group)
            .await
            .unwrap();
        // Only the accepted sibling is reachable; neither group owner approves
        // another device. Discover and pull through the real certified protocol.
        group.servers[0].abort();
        for node in &group.nodes[1..] {
            node.roster.lock().unwrap().forget(&owner.identity.public());
        }
        let mut target_work = ChannelAccountMaintenance::default();
        let mut source_work = ChannelAccountMaintenance::default();
        for _ in 0..16 {
            target.maintain_account_channels(&mut target_work).await;
            source.maintain_account_channels(&mut source_work).await;
            for group in [member_group, owned_group] {
                if target.log.lock().unwrap().conversation_len(&group).unwrap() > 0 {
                    target.await_channel_metadata(group).await.unwrap();
                }
            }
            eprintln!(
                "inheritance source={:?} target={:?} owned={:?}",
                source
                    .account_group_access(member_group)
                    .map(|value| value.role),
                target
                    .account_group_access(member_group)
                    .map(|value| value.role),
                target
                    .account_group_access(owned_group)
                    .map(|value| value.role)
            );
        }
        if target.account_group_access(member_group).unwrap().role != AccountGroupRole::Member {
            for (label, node) in [("source", source), ("target", target)] {
                let log = node.log.lock().unwrap();
                eprintln!(
                    "inheritance {label} public records {:?}",
                    log.events(&member_group)
                        .unwrap()
                        .iter()
                        .map(|event| (
                            event.id,
                            event.kind,
                            event.author.user_id(),
                            event.parents.clone()
                        ))
                        .collect::<Vec<_>>()
                );
            }
            for (peer, value) in &target_work.peers {
                eprintln!(
                    "inheritance peer={peer} pending={:?} supported={} after={:?}",
                    value.pending, value.supported, value.after
                );
            }
        }
        assert_eq!(
            target.account_group_access(member_group).unwrap().role,
            AccountGroupRole::Member
        );
        assert_eq!(
            target.account_group_access(owned_group).unwrap().role,
            AccountGroupRole::Owner
        );
        assert!(target.channel_can_manage(owned_group).unwrap());
        assert_eq!(
            target
                .channel_member_account_sets(member_group)
                .unwrap()
                .0
                .len(),
            2
        );
        assert!(
            target
                .account_group_projection(member_group)
                .unwrap()
                .authority
                .invitation_for_device(&target.identity.public(), &target.own_group_proof())
                .is_none()
        );
    }

    #[derive(Debug, Default)]
    struct LateKeyPreparation {
        source: crate::node::test_support::StartupDocumentPages,
        target: crate::node::test_support::StartupDocumentPages,
        history: crate::node::test_support::ChannelHistorySweep,
    }

    impl LateKeyPreparation {
        fn observe_target(&mut self, event: &str, record: &str) {
            self.target.observe(event);
            self.history.observe(event, record);
        }

        fn ready(&self, revision: u64) -> bool {
            self.source.ready()
                && self.target.ready()
                && self.history.included(revision) == Some(true)
        }
    }

    #[test]
    fn late_keys_require_both_startup_directions_and_the_matching_history_sweep() {
        let mut setup = LateKeyPreparation::default();
        let control = "page_end outcome=ok scope=Control completed=true pending=false after=false deferred=false";
        let directory = control.replace("Control", "Directory");
        let record = "channel=a event=b";
        let sweep = "history_sweep_committed revision=2";
        for phase in [
            control,
            &directory,
            sweep,
            "history_channel_committed revision=2 channel=a event=b",
            "history_sweep_committed revision=1",
        ] {
            setup.observe_target(phase, record);
        }
        setup.source.observe(control);
        setup.source.observe(&directory);
        assert!(
            !setup.ready(2),
            "an early or stale sweep cannot cover the record"
        );
        setup.observe_target(sweep, record);
        assert!(setup.ready(2));
        setup.source = Default::default();
        setup.observe_target(control, record);
        assert!(!setup.ready(2), "target pages cannot qualify the source");
    }

    #[tokio::test]
    async fn late_initial_receive_keys_repair_an_already_present_message_through_history() {
        use bincode::Options;
        let group = Group::new().await;
        let source = &group.nodes[1];
        let target = &group.nodes[2];
        let channel = source
            .create_account_channel_invited_if(
                "late receive keys",
                vec![group.nodes[3].account_id()],
                |commit| commit(),
            )
            .await
            .unwrap();
        source
            .send_channel_message(channel, b"before inheritance")
            .await
            .unwrap();
        // This fixture owns bare inbound listeners, so no host publisher has
        // committed the source's owned directory cut. Use the real publication
        // path before discovery; this does not run ReceiveKeys maintenance.
        source.prepare_account_group_fanout(channel).await.unwrap();
        let channel_id = hex::encode(channel.as_bytes());
        for key in [
            super::super::account_documents::AccountDocumentKey::GroupInventory {
                channel: channel_id.clone(),
                source_device: source.user_id(),
            },
            super::super::account_documents::AccountDocumentKey::GroupControl {
                channel: channel_id.clone(),
                source_device: source.user_id(),
            },
        ] {
            let document = source
                .account_document(&key)
                .unwrap()
                .expect("the real publisher must commit the owned directory cut");
            assert!(!document.payload().is_empty());
        }
        let inventory = source.group_inventory_references();
        let reference = inventory
            .get(&channel_id)
            .expect("the durable inventory must expose this owned group");
        assert_eq!(reference.owner_account_id, Some(source.account_id()));
        assert!(!reference.pending_invite);
        let mut target_work = ChannelAccountMaintenance::default();
        for _ in 0..16 {
            target.maintain_account_channels(&mut target_work).await;
            // The admitted inheritance can leave bounded canonical work. This
            // bare-listener fixture must finish it before reading membership;
            // this does not publish ReceiveKeys or fetch plaintext history.
            if target
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .has_kind(&channel, EventKind::MembershipChange)
                .unwrap()
            {
                crate::node::test_support::settle_group_metadata(target, channel);
            }
            if target
                .account_group_projection(channel)
                .unwrap()
                .state
                .is_some_and(|state| state.is_accepted_member(&target.user_id()))
            {
                break;
            }
        }
        assert!(
            target
                .account_group_projection(channel)
                .unwrap()
                .state
                .unwrap()
                .is_accepted_member(&target.user_id())
        );
        // The bare listeners have no canonical recovery owner. Inheritance
        // appended signed membership controls on both devices; settle those
        // local cuts without publishing ReceiveKeys or pulling message bodies.
        source.await_channel_metadata_owned(channel).await.unwrap();
        target.await_channel_metadata_owned(channel).await.unwrap();
        let absent = {
            let binding = target
                .channel_checkpoints
                .source_binding(channel)
                .unwrap()
                .unwrap();
            let epoch = target
                .channel_checkpoints
                .current_state(channel)
                .unwrap()
                .unwrap()
                .epoch();
            let mut distribution = target
                .channel_checkpoints
                .receiver_distribution(&binding, &source.user_id(), epoch)
                .unwrap();
            let absent = distribution.is_none();
            if let Some(value) = distribution.as_mut() {
                zeroize::Zeroize::zeroize(&mut value.chain_key);
            }
            absent
        };
        assert!(absent);
        // This is the ordinary account history worker, without channel recovery:
        // the source's first ReceiveKeys publication remains deliberately pending.
        let old_message = source
            .channel_history(channel, 20)
            .unwrap()
            .into_iter()
            .find(|row| row.text == b"before inheritance")
            .unwrap()
            .id;
        let revision = target.device_sync_policy_snapshot().1;
        let initial_record = format!("channel={channel_id} event={}", old_message.to_hex());
        let preparation = Arc::new(Mutex::new(LateKeyPreparation::default()));
        let source_startup = preparation.clone();
        let target_startup = preparation.clone();
        let wake_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed_wake = Arc::clone(&wake_ready);
        let sibling = target.identity.public();
        let trace = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let source_trace = Arc::clone(&trace);
        *source.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, event| {
            if peer == sibling {
                source_startup.lock().unwrap().source.observe(&event);
            }
            if peer == sibling && event.starts_with("wake_send_ack revision=") {
                observed_wake.store(true, Ordering::Release);
            }
            if !event.starts_with("history_") && !event.starts_with("wake_") {
                return;
            }
            let mut trace = source_trace.lock().unwrap();
            if trace.len() == 128 {
                trace.pop_front();
            }
            trace.push_back(format!("source {event}"));
        }));
        let target_trace = Arc::clone(&trace);
        let sender = source.identity.public();
        *target.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, event| {
            if peer == sender {
                target_startup
                    .lock()
                    .unwrap()
                    .observe_target(&event, &initial_record);
            }
            if !event.starts_with("history_") && !event.starts_with("wake_") {
                return;
            }
            let mut trace = target_trace.lock().unwrap();
            if trace.len() == 128 {
                trace.pop_front();
            }
            trace.push_back(format!("target {event}"));
        }));
        let history = tokio::spawn(Arc::clone(target).run_account_history_loop());
        let source_history = tokio::spawn(Arc::clone(source).run_account_history_loop());
        let source_wake = tokio::spawn(Arc::clone(source).run_account_wake_loop());
        struct AbortHistory(Vec<tokio::task::AbortHandle>);
        impl Drop for AbortHistory {
            fn drop(&mut self) {
                for task in &self.0 {
                    task.abort();
                }
            }
        }
        let _history_cleanup = AbortHistory(vec![
            history.abort_handle(),
            source_history.abort_handle(),
            source_wake.abort_handle(),
        ]);
        tokio::time::timeout(Duration::from_secs(8), async {
            while !wake_ready.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the real source hint owner must complete its first authenticated sweep");
        let old_history = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                // Plaintext becomes visible during import. Wait for the same
                // sweep and both mandatory document passes to finish before
                // a second publication competes for the cold peer sockets.
                if preparation.lock().unwrap().ready(revision)
                    && target
                        .channel_history(channel, 20)
                        .unwrap()
                        .iter()
                        .any(|row| row.id == old_message && row.text == b"before inheritance")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        if old_history.is_err() {
            eprintln!(
                "initial history source={:?} target={:?} trace={:#?}",
                source.device_sync_status(),
                target.device_sync_status(),
                trace.lock().unwrap()
            );
            for task in [history, source_history, source_wake] {
                task.abort();
                let _ = tokio::time::timeout(Duration::from_secs(3), task)
                    .await
                    .expect("history fixture owners must retire after abort");
            }
            panic!(
                "initial real history must settle: {:?}",
                preparation.lock().unwrap()
            );
        }
        let held = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let held_hook = Arc::clone(&held);
        let release_hook = Arc::clone(&release);
        let recipient = target.identity.public();
        *source.account_session_test_hook.lock().unwrap() = Some(Arc::new(move |peer, frame| {
            let matching = peer == recipient
                && matches!(frame,
                super::super::account_sync_wire::AccountHistoryFrame::ChannelHeader {
                    channel: current, event_id, ..
                } if current == *channel.as_bytes() && event_id != *old_message.as_bytes());
            if matching {
                held_hook.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            let release = Arc::clone(&release_hook);
            Box::pin(async move {
                if matching {
                    // Closing the gate releases every in-flight response,
                    // including legitimate retries of the same header.
                    let _ = release.acquire().await;
                }
            })
        }));
        struct ReleaseHistory(Arc<tokio::sync::Semaphore>);
        impl Drop for ReleaseHistory {
            fn drop(&mut self) {
                self.0.close();
            }
        }
        let _release_cleanup = ReleaseHistory(Arc::clone(&release));
        source
            .send_channel_message(channel, b"after inheritance before first keys")
            .await
            .unwrap();
        let message = source
            .channel_history(channel, 20)
            .unwrap()
            .into_iter()
            .find(|row| row.text == b"after inheritance before first keys")
            .unwrap()
            .id;
        // Delivery is now a bounded continuation. Drive the real group lane
        // while the independent initial-key history response remains gated.
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if target.log.lock().unwrap().get(&message).unwrap().is_some() {
                    break;
                }
                source
                    .distribute_channel(channel, &[target.identity.public()])
                    .await;
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("bounded delivery must transfer ciphertext before keys");
        let (epoch, author, position): (u64, String, u32) = {
            let log = target.log.lock().unwrap();
            let event = log
                .get(&message)
                .unwrap()
                .expect("actual encrypted message arrived before initial keys");
            let size = u16::from_be_bytes(event.ciphertext[..2].try_into().unwrap()) as usize;
            bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .reject_trailing_bytes()
                .deserialize(&event.ciphertext[2..2 + size])
                .unwrap()
        };
        crate::node::test_support::settle_group_metadata(target, channel);
        assert!(
            target
                .account_group_projection(channel)
                .unwrap()
                .is_authorized(message)
                .unwrap()
        );
        assert_eq!(author, source.user_id());
        let header_held = tokio::time::timeout(Duration::from_secs(8), async {
            while !held.load(std::sync::atomic::Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            header_held.is_ok(),
            "ordinary history request must reach the exact response gate"
        );
        assert!(
            !target
                .channel_history(channel, 20)
                .unwrap()
                .iter()
                .any(|row| row.id == message),
            "plaintext must remain absent until the real history header is released"
        );
        let mut source_work = ChannelAccountMaintenance::default();
        for _ in 0..4 {
            source.maintain_account_channels(&mut source_work).await;
        }
        let snapshots: Vec<_> = source
            .log
            .lock()
            .unwrap()
            .events(&channel)
            .unwrap()
            .into_iter()
            .filter_map(|event| match DeviceControl::decode(&event.ciphertext) {
                Some(DeviceControl::ReceiveKeys {
                    recipient,
                    epoch: snapshot_epoch,
                    authors,
                    positions,
                    ..
                }) if recipient == target.identity.public() && snapshot_epoch == epoch => authors
                    .into_iter()
                    .zip(positions)
                    .find(|(identity, _)| identity.user_id() == author)
                    .map(|(_, n)| n),
                _ => None,
            })
            .collect();
        assert!(!snapshots.is_empty());
        assert!(
            snapshots.iter().all(|n| *n > position),
            "first real snapshot must be later than the existing ciphertext"
        );
        let keys_arrived = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                // This fixture starts only account history/wake workers. Drive
                // the separate group recovery owner's bounded continuation;
                // account maintenance settles the local signed-key publication.
                source
                    .distribute_channel(channel, &[target.identity.public()])
                    .await;
                crate::node::test_support::settle_group_metadata(target, channel);
                let selected = (|| -> Result<bool, LogError> {
                    let Some(binding) = target.channel_checkpoints.source_binding(channel)? else {
                        return Ok(false);
                    };
                    let Some(mut distribution) = target
                        .channel_checkpoints
                        .receiver_distribution(&binding, &author, epoch)?
                    else {
                        return Ok(false);
                    };
                    let found = distribution.n > position;
                    zeroize::Zeroize::zeroize(&mut distribution.chain_key);
                    Ok(found)
                })();
                let arrived = match selected {
                    Ok(found) => found,
                    Err(LogError::StaleCursor) => false,
                    Err(error) => panic!("selected late receive-key lookup failed: {error}"),
                };
                if arrived {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            keys_arrived.is_ok(),
            "actual signed late keys must arrive while history remains held"
        );
        assert!(
            !target
                .channel_history(channel, 20)
                .unwrap()
                .iter()
                .any(|row| row.id == message)
        );
        *source.account_session_test_hook.lock().unwrap() = None;
        release.close();
        let repaired = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if target
                    .channel_history(channel, 20)
                    .unwrap()
                    .iter()
                    .any(|row| {
                        row.id == message && row.text == b"after inheritance before first keys"
                    })
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        for task in [history, source_history, source_wake] {
            task.abort();
            let _ = tokio::time::timeout(Duration::from_secs(3), task)
                .await
                .expect("history fixture owners must retire after abort");
        }
        *source.account_client_test_hook.lock().unwrap() = None;
        *target.account_client_test_hook.lock().unwrap() = None;
        assert!(
            repaired.is_ok(),
            "history must repair an authorized ciphertext whose first receive snapshot is too new"
        );
    }

    #[tokio::test]
    async fn account_maintenance_inherits_and_exchanges_messages_with_owner_offline() {
        let group = Group::new().await;
        let owner = &group.nodes[0];
        let source = &group.nodes[1];
        let target = &group.nodes[2];
        let other = &group.nodes[3];
        let channel = owner
            .create_channel(
                "three accounts",
                vec![source.identity.public(), other.identity.public()],
            )
            .await
            .unwrap();
        crate::node::test_support::complete_group_fanout(owner, channel, &[source, other]).await;
        let mut owner_work = ChannelAccountMaintenance::default();
        for _ in 0..12 {
            owner.maintain_account_channels(&mut owner_work).await;
        }
        assert!(
            owner
                .account_group_projection(channel)
                .unwrap()
                .authority
                .current_event()
                .is_some(),
            "compatible fully bound legacy group receives an owner-signed account grant"
        );
        crate::node::test_support::complete_group_fanout(owner, channel, &[source, other]).await;
        source
            .send_channel_message(channel, b"before inheritance")
            .await
            .unwrap();
        group.servers[0].abort();
        for node in &group.nodes[1..] {
            node.roster.lock().unwrap().forget(&owner.identity.public());
        }
        let mut source_work = ChannelAccountMaintenance::default();
        let mut target_work = ChannelAccountMaintenance::default();
        for _ in 0..16 {
            target.maintain_account_channels(&mut target_work).await;
            source.maintain_account_channels(&mut source_work).await;
        }
        target.await_channel_metadata(channel).await.unwrap();
        let state = target
            .account_group_projection(channel)
            .unwrap()
            .state
            .expect("inherited group is visible without its owner online");
        assert!(state.is_accepted_member(&target.user_id()));
        assert_eq!(
            target.channel_member_account_sets(channel).unwrap().0.len(),
            3
        );
        // Inheritance has already happened through the certified protocol.
        // Finish only its real public handoff before ordinary wire messages.
        crate::node::test_support::complete_group_fanout(target, channel, &[source]).await;
        crate::node::test_support::complete_group_fanout(source, channel, &[target, other]).await;
        let shared_authors = || {
            source
                .log
                .lock()
                .unwrap()
                .events(&channel)
                .unwrap()
                .into_iter()
                .filter(|event| event.author.ed25519_pub() == &source.identity.public().ed25519_pub)
                .filter_map(|event| match DeviceControl::decode(&event.ciphertext) {
                    Some(DeviceControl::ReceiveKeys { authors, .. }) => Some(authors),
                    _ => None,
                })
                .flatten()
                .map(|author| author.user_id())
                .collect::<Vec<_>>()
        };
        assert!(
            !shared_authors().contains(&other.user_id()),
            "not-yet-learned receive chain is absent from initial bootstrap"
        );
        target
            .send_channel_message(channel, b"from independently enrolled device")
            .await
            .unwrap();
        source
            .send_channel_message(channel, b"after inheritance")
            .await
            .unwrap();
        other
            .send_channel_message(channel, b"other account still participates")
            .await
            .unwrap();
        for publisher in [target, source, other] {
            crate::node::test_support::complete_group_fanout(publisher, channel, &[]).await;
        }
        // These bare servers have no participant plaintext recovery task.
        // Drive its real bounded owners before checking history and sharing
        // the newly received author's chain; the owner stays offline.
        for node in [source, target, other] {
            node.await_channel_metadata(channel).await.unwrap();
            node.process_channel(channel);
        }
        tokio::task::yield_now().await;
        for _ in 0..4 {
            source.maintain_account_channels(&mut source_work).await;
        }
        assert!(
            shared_authors().contains(&other.user_id()),
            "late-learned receive chain gets a durable incremental bootstrap"
        );
        let shared_count = shared_authors().len();
        source_work = ChannelAccountMaintenance::default();
        for _ in 0..4 {
            source.maintain_account_channels(&mut source_work).await;
        }
        assert_eq!(
            shared_authors().len(),
            shared_count,
            "restarting the coordinator uses durable author coverage and does not republish keys"
        );
        for node in [source, target, other] {
            node.await_channel_metadata(channel).await.unwrap();
            node.process_channel(channel);
        }
        let projection = source.account_group_projection(channel).unwrap();
        let before = source
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        let authority = &projection.authority;
        let current = authority.current_event().unwrap();
        let mut grant = authority.grants()[0].id().unwrap();
        assert!(grant_still_current(authority, current, grant));
        assert!(!grant_still_current(
            authority,
            crate::eventlog::EventId::new([0; 32]),
            grant
        ));
        grant.incarnation[0] ^= 1;
        assert!(!grant_still_current(authority, current, grant));
        for _ in 0..3 {
            assert!(
                !source
                    .share_account_receive_keys(
                        channel,
                        &projection,
                        &mut source_work,
                        &mut crate::eventlog::sync::network::PreparationBudget::default(),
                    )
                    .unwrap()
            );
        }
        assert_eq!(
            source
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before,
            "unchanged current receiver sharing must not reopen signed history"
        );
        assert!(
            source
                .channel_history(channel, 20)
                .unwrap()
                .iter()
                .any(|entry| entry.text == b"from independently enrolled device")
        );
        assert!(
            target
                .channel_history(channel, 20)
                .unwrap()
                .iter()
                .any(|entry| entry.text == b"after inheritance")
        );
        assert!(
            target
                .channel_history(channel, 20)
                .unwrap()
                .iter()
                .any(|entry| entry.text == b"other account still participates")
        );
        assert!(
            !target
                .channel_history(channel, 20)
                .unwrap()
                .iter()
                .any(|entry| entry.text == b"before inheritance")
        );
    }
    #[tokio::test]
    async fn account_maintenance_defers_unknown_capability_conflicting_binding_and_pending_legacy()
    {
        let group = Group::new().await;
        let owner = &group.nodes[0];
        let channel = owner
            .create_channel(
                "legacy",
                vec![
                    group.nodes[1].identity.public(),
                    group.nodes[3].identity.public(),
                ],
            )
            .await
            .unwrap();
        let mut work = ChannelAccountMaintenance::default();
        let generation = owner.privacy.generation.load(Ordering::Acquire);
        let first = owner.routing_peer(&group.nodes[1].user_id()).unwrap();
        let value = work.capability(&first, generation);
        value.supported = true;
        value.proof = Some(Announce::new_with_account(
            &group.nodes[1].identity,
            &group.nodes[1].account,
            "source",
            first.addr.port(),
        ));
        value.probe_at = Instant::now() + REFRESH;
        assert!(
            owner
                .commit_account_maintenance(channel, &mut work)
                .unwrap()
                .is_none()
        );
        assert!(
            owner
                .account_group_projection(channel)
                .unwrap()
                .authority
                .current_event()
                .is_none()
        );
        let peer = owner.routing_peer(&group.nodes[3].user_id()).unwrap();
        let value = work.capability(&peer, generation);
        value.supported = true;
        value.proof = Some(Announce::new_with_account(
            &group.nodes[3].identity,
            &group.nodes[3].account,
            "other",
            peer.addr.port(),
        ));
        value.probe_at = Instant::now() + REFRESH;
        let changed = Announce::new_with_account(
            &group.nodes[3].identity,
            &Account::generate(),
            "changed account",
            peer.addr.port(),
        );
        owner
            .roster
            .lock()
            .unwrap()
            .update(&changed, peer.addr.ip(), &owner.user_id());
        assert!(
            owner
                .commit_account_maintenance(channel, &mut work)
                .unwrap()
                .is_none()
        );
        assert!(
            owner
                .account_group_projection(channel)
                .unwrap()
                .authority
                .current_event()
                .is_none(),
            "a changed UDP account claim cannot replace the authenticated capability binding"
        );
        let pending = owner
            .create_channel_invited("pending", vec![group.nodes[1].identity.public()])
            .await
            .unwrap();
        assert!(
            owner
                .commit_account_maintenance(pending, &mut work)
                .unwrap()
                .is_none()
        );
        assert!(
            owner
                .account_group_projection(pending)
                .unwrap()
                .authority
                .current_event()
                .is_none()
        );
    }

    #[tokio::test]
    async fn account_maintenance_capability_is_bounded_and_invalidated_by_full_key_route_and_privacy_generation()
     {
        let group = Group::new().await;
        let owner = &group.nodes[0];
        let mut peer = owner.routing_peer(&group.nodes[1].user_id()).unwrap();
        let mut work = ChannelAccountMaintenance::default();
        let value = work.capability(&peer, 1);
        value.probe_at = Instant::now() + RETRY;
        let deadline = value.probe_at;
        assert_eq!(
            work.capability(&peer, 1).probe_at,
            deadline,
            "repeated discovery cannot bypass unsupported cooldown"
        );
        peer.addr.set_port(peer.addr.port().wrapping_add(1));
        assert!(
            work.capability(&peer, 1).probe_at < deadline,
            "new route gets a bounded fresh probe"
        );
        let value = work.capability(&peer, 1);
        value.supported = true;
        value.probe_at = Instant::now() + REFRESH;
        assert!(work.supports(&peer.public, 1));
        assert!(!work.supports(&peer.public, 2));
        assert!(!work.capability(&peer, 2).supported);
        let value = work.capability(&peer, 2);
        value.supported = true;
        value.probe_at = Instant::now() + REFRESH;
        peer.public.x25519_pub[0] ^= 1;
        assert!(
            !work.capability(&peer, 2).supported,
            "same Ed key with changed X key is a different full device identity"
        );
        for _ in 0..MAX_PEERS + 1 {
            peer.public = DeviceIdentity::generate().public();
            work.capability(&peer, 2);
        }
        assert_eq!(work.peers.len(), MAX_PEERS);
    }
    #[tokio::test]
    async fn account_maintenance_unknown_legacy_owner_needs_explicit_source_consent() {
        let group = Group::new().await;
        let node = &group.nodes[0];
        let channel = crate::channel::new_channel_id();
        let meta = crate::channel::ChannelMeta {
            name: "pre-upgrade legacy".into(),
            members: vec![node.identity.public()],
            owner: node.user_id(),
            epoch: 0,
        };
        node.append_event(channel, EventKind::MembershipChange, meta.encode())
            .unwrap();
        node.process_channel(channel);
        crate::node::test_support::settle_group_metadata(node, channel);
        let mut work = ChannelAccountMaintenance::default();
        assert!(
            node.commit_account_maintenance(channel, &mut work)
                .unwrap()
                .is_none(),
            "same current account and device UID alone are not migration consent"
        );
        assert!(
            node.authorize_legacy_channel_migration_if(|_| Ok(()))
                .is_err()
        );
        assert!(
            node.commit_account_maintenance(channel, &mut work)
                .unwrap()
                .is_none()
        );
        node.authorize_legacy_channel_migration_if(|commit| commit())
            .unwrap();
        assert!(
            node.commit_account_maintenance(channel, &mut work)
                .unwrap()
                .is_some()
        );
        assert!(
            node.account_group_projection(channel)
                .unwrap()
                .authority
                .current_event()
                .is_some()
        );
    }

    #[tokio::test]
    async fn account_maintenance_rejects_inflight_legacy_invitation_after_migration() {
        let group = Group::new().await;
        let owner = &group.nodes[0];
        let target = &group.nodes[3];
        let channel = owner
            .create_channel_invited("legacy invitation", vec![])
            .await
            .unwrap();
        assert!(owner.channel_owner_account_id(channel).is_none());
        let result = owner
            .add_channel_member_if(channel, target.identity.public(), |commit| {
                // The caller holds the policy read guard. Let maintenance win
                // the membership lock after preparation and before commit.
                {
                    let _membership = owner.channel_membership_commit.lock().unwrap();
                    owner.commit_account_maintenance(
                        channel,
                        &mut ChannelAccountMaintenance::default(),
                    )?;
                }
                commit()
            })
            .await;
        assert!(matches!(
            result,
            Err(NodeError::Channel(reason)) if reason == "group authority changed; retry the account invitation"
        ));
        let migrated = owner.account_group_projection(channel).unwrap();
        let account = target.account.public().ed25519_pub;
        assert!(migrated.authority.current_event().is_some());
        assert!(migrated.invited.is_empty());
        assert!(migrated.authority.account_grant(&account).is_none());

        // Only a fresh invitation can verify the target against account authority.
        owner
            .add_channel_member(channel, target.identity.public())
            .await
            .unwrap();
        let invited = owner.account_group_projection(channel).unwrap();
        assert_eq!(invited.invited.len(), 1);
        assert!(invited.authority.account_grant(&account).unwrap().pending);
    }

    #[tokio::test]
    async fn account_maintenance_pending_tail_keeps_the_accepted_control_fanout() {
        let group = Group::new().await;
        let node = &group.nodes[0];
        let channel = crate::channel::new_channel_id();
        let members = vec![node.identity.public()];
        node.append_event(
            channel,
            EventKind::MembershipChange,
            crate::channel::ChannelMeta {
                name: "bounded maintenance fanout".into(),
                members: members.clone(),
                owner: node.user_id(),
                epoch: 0,
            }
            .encode(),
        )
        .unwrap();
        crate::node::test_support::settle_group_metadata(node, channel);
        node.authorize_legacy_channel_migration_if(|commit| commit())
            .unwrap();
        let mut work = ChannelAccountMaintenance::default();
        let mut budget = crate::eventlog::sync::network::PreparationBudget {
            rows: 2,
            ..Default::default()
        };
        let fanout = node
            .commit_account_maintenance_with_budget(channel, &mut work, &mut budget)
            .unwrap();
        assert_eq!(fanout.fanout, Some(members));
        assert!(
            matches!(
                node.account_group_projection(channel),
                Err(LogError::StaleCursor)
            ),
            "the accepted authority must retain its fanout when this turn cannot finish its tail"
        );
        let accepted = node
            .log
            .lock()
            .unwrap()
            .events(&channel)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == EventKind::ChannelAccountAuthority)
            .map(|event| event.id)
            .collect::<Vec<_>>();
        assert_eq!(accepted.len(), 1);
        node.await_channel_metadata(channel).await.unwrap();
        assert!(
            node.commit_account_maintenance(channel, &mut work)
                .unwrap()
                .is_none(),
            "unchanged maintenance must not schedule another network fanout"
        );
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .events(&channel)
                .unwrap()
                .into_iter()
                .filter(|event| event.kind == EventKind::ChannelAccountAuthority)
                .map(|event| event.id)
                .collect::<Vec<_>>(),
            accepted
        );
    }

    #[tokio::test]
    async fn settled_account_channel_maintenance_is_quiet_and_changed_source_retries() {
        fn queued(node: &Node, channel: ConversationId) -> bool {
            node.storage
                .database()
                .read(|c| {
                    Ok(c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM channel_runtime_work WHERE channel=?1)",
                        [channel.as_bytes().as_slice()],
                        |r| r.get(0),
                    )?)
                })
                .unwrap()
        }
        fn drain(node: &Node, channel: ConversationId) {
            for _ in 0..64 {
                node.process_channel_reception_inner(channel, "live")
                    .unwrap();
                if !queued(node, channel) {
                    break;
                }
            }
            assert!(
                !queued(node, channel),
                "fixture must retire its actual reception lane"
            );
        }
        fn assert_quiet(
            node: &Node,
            channel: ConversationId,
            work: &mut ChannelAccountMaintenance,
        ) {
            assert!(
                !queued(node, channel),
                "measure fully drained demand, not queue deduplication"
            );
            let database = node.storage.database();
            let changes = database.read(|c| Ok(c.total_changes())).unwrap();
            let commits = database.successful_write_commits();
            let reads = node
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts();
            for _ in 0..8 {
                assert!(
                    node.commit_account_maintenance(channel, work)
                        .unwrap()
                        .is_none()
                );
                node.process_channel_reception_inner(channel, "live")
                    .unwrap();
                assert!(!queued(node, channel));
            }
            assert_eq!(
                database.read(|c| Ok(c.total_changes())).unwrap(),
                changes,
                "settled account maintenance must not recreate and retire its durable lane"
            );
            assert_eq!(database.successful_write_commits(), commits);
            assert_eq!(
                node.log
                    .lock()
                    .unwrap()
                    .repository()
                    .unwrap()
                    .body_read_counts(),
                reads
            );
        }

        let group = Group::new().await;
        let node = &group.nodes[0];
        let channel = node
            .create_channel("quiet account maintenance", vec![])
            .await
            .unwrap();
        let mut work = ChannelAccountMaintenance::default();
        node.commit_account_maintenance(channel, &mut work).unwrap();
        node.await_channel_metadata(channel).await.unwrap();
        assert!(
            node.account_group_projection(channel)
                .unwrap()
                .authority
                .current_event()
                .is_some()
        );
        drain(node, channel);
        assert_quiet(node, channel, &mut work);

        // A real source tail must still leave durable demand when this turn has
        // no preparation allowance, then recover through the same entry point.
        for _ in 0..8 {
            node.append_event(channel, EventKind::Message, vec![0; 64])
                .unwrap();
        }
        let mut exhausted = crate::eventlog::sync::network::PreparationBudget {
            rows: 0,
            ..Default::default()
        };
        assert!(matches!(
            node.commit_account_maintenance_with_budget(channel, &mut work, &mut exhausted),
            Err(NodeError::Log(LogError::StaleCursor))
        ));
        assert!(
            queued(node, channel),
            "unfinished changed source must retain durable recovery demand"
        );
        node.await_channel_metadata(channel).await.unwrap();
        drain(node, channel);
        assert_quiet(node, channel, &mut work);
    }

    fn add_route(node: &Node, peer: &Node) {
        let mut roster = node.roster.lock().unwrap();
        let proof = roster
            .announcement(&peer.identity.public())
            .unwrap()
            .clone();
        roster.update(
            &proof,
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)),
            &node.user_id(),
        );
    }

    #[tokio::test]
    async fn account_maintenance_ignores_only_relay_address_changes() {
        use crate::node::test_support::node_with_files;
        let dir = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let office = Announce::new_post_office_with_account(&device, &account, "relay", 47475);
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &office,
        );
        // A non-member makes eligibility visit every local group.
        let other = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "other",
            47476,
        );
        let update = |proof: &Announce, ip| {
            node.roster.lock().unwrap().update(
                proof,
                Ipv4Addr::new(127, 0, 0, ip).into(),
                &node.user_id(),
            );
        };
        update(&office, 1);
        update(&other, 1);
        for _ in 0..3 {
            let id = node.create_channel("local", Vec::new()).await.unwrap();
            node.await_channel_metadata(id).await.unwrap();
        }
        let mut work = ChannelAccountMaintenance::default();
        node.maintain_account_channels(&mut work).await;
        let scheduled = work.input(&node).await.unwrap();
        let deadline = Instant::now() + REFRESH;
        work.observed_input = Some(scheduled);
        work.input = Some(scheduled);
        work.run_at = Some(deadline);
        let before = work.eligibility_reads;
        let reads = || node.channel_checkpoints.state_hydrations();
        let start = reads();
        for ip in 2..=5 {
            update(&office, ip);
            node.maintain_account_channels_after_wake(&mut work, true)
                .await;
        }
        assert_eq!((work.eligibility_reads - before, reads() - start), (0, 0));
        assert_eq!(work.input, Some(scheduled));
        assert_eq!(work.run_at, Some(deadline));

        // An ordinary route and removal of a live shadow both require a new pass.
        update(&other, 2);
        node.maintain_account_channels_after_wake(&mut work, true)
            .await;
        assert_eq!((work.eligibility_reads - before, reads() - start), (1, 3));
        node.roster.lock().unwrap().forget(&office.public());
        node.maintain_account_channels_after_wake(&mut work, true)
            .await;
        assert_eq!(work.eligibility_reads - before, 2);
    }

    #[test]
    fn binding_rotation_checks_only_until_a_live_member_and_scopes_the_page_cursor() {
        let ids: Vec<_> = (0..128).map(|i| ConversationId::new([i; 32])).collect();
        let mut checked = Vec::new();
        let first = BindingRotation::First
            .select(&ids, |id| {
                checked.push(id);
                Ok(true)
            })
            .unwrap();
        assert_eq!(first, Some((ids[0], None)));
        assert_eq!(checked, [ids[0]]);
        let rotation = BindingRotation::Resume(ids[30], Some("device".into()));
        assert!(rotation.has_more());
        assert_eq!(
            rotation.select(&ids, |_| Ok(true)).unwrap(),
            Some((ids[30], Some("device".into())))
        );
        // Removal between pages, including a disappearing ID, cannot
        // transfer a cursor into a different group's device list.
        checked.clear();
        assert_eq!(
            rotation
                .select(&ids, |id| {
                    checked.push(id);
                    Ok(id == ids[32])
                })
                .unwrap(),
            Some((ids[32], None))
        );
        assert_eq!(checked, ids[30..=32]);
        assert_eq!(
            rotation.select(&ids[31..], |_| Ok(true)).unwrap(),
            Some((ids[31], None))
        );
        let retry = BindingRotation::Resume(ids[30], None);
        assert!(!retry.has_more());
        assert_eq!(
            retry.select(&ids, |_| Ok(true)).unwrap(),
            Some((ids[30], None))
        );
        let after = BindingRotation::After(ids[127]);
        assert_eq!(after.select(&ids, |_| Ok(true)).unwrap(), first);
        assert_eq!(after.select(&[], |_| unreachable!()).unwrap(), None);
        let after = BindingRotation::After(ids[30]);
        assert_eq!(
            after.select(&ids, |_| Ok(true)).unwrap(),
            Some((ids[31], None))
        );
        checked.clear();
        assert_eq!(
            after
                .select(&ids, |id| {
                    checked.push(id);
                    Ok(false)
                })
                .unwrap(),
            None
        );
        assert_eq!(checked.len(), ids.len());
        assert_eq!(checked[..97], ids[31..]);
        assert_eq!(checked[97..], ids[..31]);
        assert!(matches!(
            after.select(&ids, |_| Err(LogError::StaleCursor)),
            Err(LogError::StaleCursor)
        ));
    }

    #[tokio::test]
    async fn deferred_account_maintenance_requalifies_routes_without_settling_or_sliding() {
        let group = Group::new().await;
        let node = &group.nodes[1];
        let sibling = &group.nodes[2];
        let peer = node.routing_peer(&sibling.user_id()).unwrap();
        let mut work = ChannelAccountMaintenance::default();
        let deadline = Instant::now() + REFRESH;
        let value = work.capability(&peer, node.privacy.generation.load(Ordering::Acquire));
        value.supported = true;
        value.probe_at = deadline;
        value.poll_at = deadline;
        value.binding_poll_at = deadline;
        work.observed_input = Some(work.input(node).await.unwrap());
        work.run_at = Some(deadline);

        add_route(node, &group.nodes[3]);
        node.maintain_account_channels_after_wake(&mut work, true)
            .await;
        assert_eq!((work.eligibility_reads, work.local_list_reads), (1, 0));
        assert_eq!(work.observed_input, Some(work.input(node).await.unwrap()));
        assert!(
            work.input.is_none(),
            "a deferred cycle cannot acknowledge work"
        );
        assert_eq!(work.run_at, Some(deadline));
        node.maintain_account_channels_after_wake(&mut work, true)
            .await;
        assert_eq!(
            work.eligibility_reads, 1,
            "the same notification was already qualified"
        );

        add_route(node, sibling);
        node.maintain_account_channels_after_wake(&mut work, true)
            .await;
        assert!(
            work.local_list_reads > 0,
            "a changed sibling must trigger work"
        );
        let reads = work.local_list_reads;
        work.input = None;
        work.run_at = Some(Instant::now());
        node.maintain_account_channels_after_wake(&mut work, true)
            .await;
        assert!(work.local_list_reads > reads, "a due retry was postponed");
    }

    #[tokio::test]
    async fn account_maintenance_unrelated_route_preserves_successful_inventory_deadlines() {
        let group = Group::new().await;
        let node = &group.nodes[1];
        let sibling = &group.nodes[2];
        let peer = node.routing_peer(&sibling.user_id()).unwrap();
        let mut work = ChannelAccountMaintenance::default();
        let generation = node.privacy.generation.load(Ordering::Acquire);
        let deadline = Instant::now() + REFRESH;
        let value = work.capability(&peer, generation);
        value.supported = true;
        value.probe_at = deadline;
        value.poll_at = deadline;
        value.binding_poll_at = deadline;
        let before = work.input(node).await.unwrap();
        work.observed_input = Some(before);
        work.input = Some(before);
        work.run_at = Some(deadline);

        add_route(node, &group.nodes[3]);
        let changed = work.input(node).await.unwrap();
        assert_ne!(before.candidates, changed.candidates);
        assert_eq!(before.inventory, changed.inventory);
        node.maintain_account_channels_after_wake(&mut work, true)
            .await;
        assert_eq!(
            work.eligibility_reads, 1,
            "new addresses still need qualification"
        );
        assert_eq!(work.local_list_reads, 0);
        assert_eq!(work.input, Some(changed));
        assert_eq!(work.run_at, Some(deadline));
        let retained = &work.peers[&sibling.user_id()];
        assert_eq!(
            (retained.poll_at, retained.binding_poll_at),
            (deadline, deadline)
        );
        assert!(retained.binding_turn);

        // The same change on an admitted sibling must reset its capability.
        add_route(node, sibling);
        node.maintain_account_channels_after_wake(&mut work, true)
            .await;
        assert_eq!(work.eligibility_reads, 2);
        assert!(work.local_list_reads > 0);
        assert!(
            work.peers[&sibling.user_id()]
                .routes
                .iter()
                .any(|route| { route.ip() == IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)) })
        );
        assert_ne!(work.input(node).await.unwrap().inventory, changed.inventory);
    }

    #[tokio::test]
    async fn unchanged_channel_maintenance_does_not_rehydrate_projection_or_distributions() {
        let group = Group::new().await;
        let node = &group.nodes[0];
        let channel = node
            .create_account_channel_invited_if("idle producer", vec![], |commit| commit())
            .await
            .unwrap();
        let mut work = ChannelAccountMaintenance::default();
        for _ in 0..4 {
            node.maintain_account_channels(&mut work).await;
            node.await_channel_metadata(channel).await.unwrap();
        }
        let (_, deadline) = work.settled[channel.as_bytes()];
        assert!(
            deadline.is_none(),
            "a settled group with no inherited sender repair or sibling recipient has no key deadline"
        );
        work.run_at = Some(Instant::now());
        let hydrations = node.channel_checkpoints.projection_hydrations();
        let before = (work.projection_reads, work.distribution_reads);
        let display = node.group_projection_revision().unwrap();
        let scheduled = work.input(node).await.unwrap();
        node.set_device_hostname(Some("Office desktop")).unwrap();
        assert_ne!(display, node.group_projection_revision().unwrap());
        assert_eq!(
            scheduled,
            work.input(node).await.unwrap(),
            "descriptive hostname reopened account membership maintenance"
        );
        assert!(
            before.0 > 0,
            "fixture must execute the real projection owner"
        );
        for _ in 0..8 {
            node.maintain_account_channels(&mut work).await;
            assert!(node.maintain_one_account_channel(channel, &mut work).await);
        }
        assert!(
            work.deadline().saturating_duration_since(Instant::now()) >= Duration::from_secs(290),
            "quiet maintenance must park at sparse recovery, not a hot tick"
        );
        assert_eq!(
            (work.projection_reads, work.distribution_reads),
            before,
            "unchanged producer must not hydrate projection or sender distributions"
        );
        assert_eq!(
            node.channel_checkpoints.projection_hydrations(),
            hydrations,
            "measure all published projection hydration, not only commit calls"
        );
        use crate::node::account_documents::AccountDocumentDomain;
        let lists = work.local_list_reads;
        let parked = work.deadline();
        let custody = node.observe_channel_custody_revision().await.unwrap();
        let display = node.group_projection_revision().unwrap();
        for _ in 0..8 {
            node.documents_changed_domain(Some(AccountDocumentDomain::ChannelCustody));
            node.maintain_account_channels_after_wake(&mut work, true)
                .await;
        }
        assert_eq!(
            work.local_list_reads, lists,
            "holder reports relisted groups"
        );
        assert_eq!(work.deadline(), parked);
        assert_eq!(work.input(node).await.unwrap(), scheduled);
        assert_ne!(
            node.observe_channel_custody_revision().await.unwrap(),
            custody
        );
        assert_ne!(node.group_projection_revision().unwrap(), display);

        add_route(node, &group.nodes[3]);
        node.maintain_account_channels(&mut work).await;
        assert_eq!(work.local_list_reads, lists);
        work.run_at = Some(Instant::now());
        node.maintain_account_channels(&mut work).await;
        assert!(
            work.local_list_reads > lists,
            "due repair must still inspect the roster"
        );
        assert_eq!((work.projection_reads, work.distribution_reads), before);
        node.append_event(channel, EventKind::Message, vec![0; 64])
            .unwrap();
        assert!(node.maintain_one_account_channel(channel, &mut work).await);
        assert!(
            work.projection_reads > before.0,
            "source changes must invalidate scheduling evidence"
        );
        for domain in [
            Some(AccountDocumentDomain::GroupInventory),
            Some(AccountDocumentDomain::GroupControl),
            None,
        ] {
            let prior = work.input(node).await.unwrap();
            node.documents_changed_domain(domain);
            assert_ne!(work.input(node).await.unwrap(), prior);
            assert_eq!(
                node.observe_account_channel_wake_revision().await.unwrap(),
                node.observe_account_channel_revision().await.unwrap()
            );
        }
    }

    #[tokio::test]
    async fn failed_capability_retains_pending_inventory_without_a_short_retry_loop() {
        let group = Group::new().await;
        let node = &group.nodes[1];
        let channel = node
            .create_channel("cooled pending inventory", vec![])
            .await
            .unwrap();
        node.await_channel_metadata(channel).await.unwrap();
        let peer = node.routing_peer(&group.nodes[2].user_id()).unwrap();
        let mut work = ChannelAccountMaintenance::default();
        let value = work.capability(&peer, node.privacy.generation.load(Ordering::Acquire));
        value.supported = false;
        value.probe_at = Instant::now() + RETRY;
        value.pending.push_back(channel);
        for _ in 0..4 {
            node.maintain_account_channels(&mut work).await;
        }
        assert_eq!(work.peers[&peer.public.user_id()].pending.len(), 1);
        assert!(
            work.input.is_some(),
            "failed capability must park retained inventory until its probe deadline"
        );
        assert!(
            work.deadline().saturating_duration_since(Instant::now()) >= Duration::from_secs(50)
        );
    }

    #[tokio::test]
    async fn failed_sibling_page_parks_its_cursor_until_the_retry_is_due() {
        let group = Group::new().await;
        let node = &group.nodes[1];
        let channel = node
            .create_channel("paged inventory", vec![])
            .await
            .unwrap();
        node.await_channel_metadata(channel).await.unwrap();
        let peer = node.routing_peer(&group.nodes[2].user_id()).unwrap();
        let mut work = ChannelAccountMaintenance::default();
        let value = work.capability(&peer, node.privacy.generation.load(Ordering::Acquire));
        let (_, proof) = node
            .query_account_groups_verified(&peer, AccountGroupRequest::Capability)
            .await
            .unwrap();
        value.proof = Some(proof);
        // Keep the independent binding lane on its own later deadline
        // even if the first local channel publication changes the input.
        value.binding_failed = true;
        value.supported = true;
        value.probe_at = Instant::now() + REFRESH;
        value.binding_poll_at = value.probe_at;
        // The previous page was consumed. Its continuation failed, so the
        // cursor must survive but no sibling exchange is due yet.
        value.after = Some(channel);
        value.poll_failed = true;
        let retry = Instant::now() + RETRY;
        value.poll_at = retry;
        // Allow local publication to converge independently of the page.
        for _ in 0..3 {
            node.maintain_account_channels(&mut work).await;
        }
        let before = work.eligibility_reads;
        let reads = || node.channel_checkpoints.state_hydrations();
        let start = reads();
        for _ in 0..4 {
            node.maintain_account_channels(&mut work).await;
        }
        let scans = work.eligibility_reads - before;
        let states = reads() - start;
        assert_eq!((scans, states), (0, 0), "a failed page cannot run yet");
        assert_eq!(work.deadline(), retry);
        let value = work.peers.get_mut(&peer.public.user_id()).unwrap();
        assert_eq!(value.after, Some(channel));
        assert!(value.poll_failed && value.pending.is_empty());
        let now = Instant::now();
        assert!(!value.has_ready_continuation(now));
        assert!(value.has_ready_continuation(retry));
        value.pending.push_back(channel);
        assert!(value.has_ready_continuation(now));
        value.pending.clear();
        value.binding = BindingRotation::Resume(channel, Some("next".to_owned()));
        assert!(value.has_ready_continuation(now));
        value.binding = BindingRotation::First;
        // Make both deadlines due together without a wall-clock sleep.
        value.poll_at = Instant::now();
        work.run_at = Some(value.poll_at);
        node.maintain_account_channels(&mut work).await;
        assert!(work.eligibility_reads > before);
        let value = &work.peers[&peer.public.user_id()];
        assert!(!value.poll_failed && value.after.is_none());
    }

    #[tokio::test]
    async fn unvisited_new_peer_retains_its_initial_probe_deadline() {
        let group = Group::new().await;
        let node = &group.nodes[0];
        let channel = node
            .create_channel(
                "new maintenance peer",
                vec![
                    group.nodes[1].identity.public(),
                    group.nodes[3].identity.public(),
                ],
            )
            .await
            .unwrap();
        node.await_channel_metadata(channel).await.unwrap();
        let mut peers: Vec<_> = node
            .routing_peers()
            .into_iter()
            .filter(|peer| node.group_member(&peer.public).unwrap())
            .collect();
        peers.sort_unstable_by_key(|peer| peer.public.user_id());
        assert!(peers.len() >= 2);
        let mut work = ChannelAccountMaintenance::default();
        let existing = work.capability(&peers[0], node.privacy.generation.load(Ordering::Acquire));
        existing.probe_at = Instant::now() + REFRESH;
        node.maintain_account_channels(&mut work).await;
        assert!(
            work.peers.contains_key(&peers[1].public.user_id()),
            "new unvisited peer must own its initial deadline"
        );
        assert!(
            work.deadline().saturating_duration_since(Instant::now()) <= Duration::from_secs(3)
        );
    }

    #[tokio::test]
    async fn private_sibling_authentication_invalidates_once_without_public_roster_changes() {
        let group = Group::new().await;
        let node = &group.nodes[1];
        let source = &group.nodes[2];
        let address = node.routing_peer(&source.user_id()).unwrap().addr;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let endpoint = listener.local_addr().unwrap();
        for (index, owner, port) in [(1, node, endpoint.port()), (2, source, address.port())] {
            owner
                .configure_privacy(
                    &group._dir.path().join(index.to_string()),
                    "pw",
                    &owner.signed_announce("private sibling", port),
                    Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
                )
                .unwrap();
        }
        source.set_invisible(true).await.unwrap();
        let proof = source.signed_announce("private sibling", address.port());
        {
            let mut guard = node.privacy.state.write().unwrap();
            let state = guard.as_mut().unwrap();
            state.proofs.record(&proof).unwrap();
            state
                .routes
                .record(&source.identity.public(), address.ip())
                .unwrap();
        }
        *node.roster.lock().unwrap() = Roster::default();
        // The hidden sibling initiates both handshakes. Its cached address
        // cannot authorize an outbound connection from the visible device.
        source.roster.lock().unwrap().update(
            &node.signed_announce("private sibling", endpoint.port()),
            endpoint.ip(),
            &source.user_id(),
        );
        let authenticate = || async {
            let public = node.identity.public();
            let (dialed, accepted) = tokio::join!(source.privacy_dial(endpoint, &public), async {
                let (stream, _) = listener.accept().await.unwrap();
                node.privacy_accept(stream).await
            });
            drop((dialed.unwrap(), accepted.unwrap()));
        };
        let work = ChannelAccountMaintenance::default();
        let before = work.input(node).await.unwrap();
        let mut changes = node.subscribe_sibling_availability();
        tokio::time::timeout(Duration::from_secs(5), authenticate())
            .await
            .unwrap();
        assert!(
            changes.has_changed().unwrap(),
            "real private authentication must wake the owner"
        );
        changes.borrow_and_update();
        let available = work.input(node).await.unwrap();
        assert_ne!(
            available, before,
            "the new watch must invalidate the producer gate"
        );
        assert!(node.roster.lock().unwrap().peers().is_empty());
        tokio::time::timeout(Duration::from_secs(5), authenticate())
            .await
            .unwrap();
        assert!(
            !changes.has_changed().unwrap(),
            "unchanged authentication renewal must coalesce"
        );
        assert_eq!(work.input(node).await.unwrap(), available);
    }

    #[tokio::test]
    async fn deferred_channel_is_not_acknowledged_by_another_channels_success() {
        let group = Group::new().await;
        let node = &group.nodes[0];
        let deferred = node.create_channel("deferred", vec![]).await.unwrap();
        let ready = node.create_channel("ready", vec![]).await.unwrap();
        node.await_channel_metadata(deferred).await.unwrap();
        node.await_channel_metadata(ready).await.unwrap();
        *node.account_channel_maintenance_test_hook.lock().unwrap() =
            Some(Arc::new(move |channel| channel != deferred));
        let mut work = ChannelAccountMaintenance::default();
        for _ in 0..8 {
            node.maintain_account_channels(&mut work).await;
        }
        assert!(
            work.settled.contains_key(ready.as_bytes()),
            "the other channel must complete real maintenance"
        );
        assert!(!work.settled.contains_key(deferred.as_bytes()));
        assert!(
            work.input.is_none(),
            "one ready channel cannot acknowledge another channel's deferred work"
        );
        assert!(
            work.deadline().saturating_duration_since(Instant::now()) <= Duration::from_secs(3)
        );
        let reads = work.local_list_reads;
        for _ in 0..8 {
            node.maintain_account_channels(&mut work).await;
        }
        assert!(
            work.local_list_reads - reads <= 4,
            "a stable two-channel rotation rebuilt the full list {} times",
            work.local_list_reads - reads
        );
        assert!(work.input.is_none());
        let observed = work.input(node).await.unwrap();
        assert_eq!(work.observed_input, Some(observed));
        assert!(work.deadline() > Instant::now());
        let eligibility = work.eligibility_reads;
        for _ in 0..8 {
            node.maintain_account_channels_after_wake(&mut work, true)
                .await;
        }
        assert_eq!(
            work.eligibility_reads, eligibility,
            "unchanged ordinary notifications must respect the deferred owner's retry deadline"
        );
        assert!(
            work.input.is_none(),
            "parking cannot acknowledge deferred work"
        );
        work.run_at = Some(Instant::now());
        node.maintain_account_channels_after_wake(&mut work, true)
            .await;
        assert!(
            work.eligibility_reads > eligibility,
            "a due retry must advance real eligibility"
        );
        let eligibility = work.eligibility_reads;
        assert!(work.deadline() > Instant::now());
        let reads = work.local_list_reads;
        node.privacy
            .projection_revision
            .fetch_add(1, Ordering::SeqCst);
        assert_ne!(work.input(node).await.unwrap(), observed);
        node.maintain_account_channels_after_wake(&mut work, true)
            .await;
        assert!(
            work.eligibility_reads > eligibility,
            "fresh semantics bypass the retry wait"
        );
        assert!(
            work.local_list_reads > reads,
            "fresh input must rediscover the current list"
        );
        let eligibility = work.eligibility_reads;
        node.maintain_account_channels_after_wake(&mut work, false)
            .await;
        assert!(
            work.eligibility_reads > eligibility,
            "event-only recovery cannot wait on a disabled timer"
        );
        *node.account_channel_maintenance_test_hook.lock().unwrap() = None;
        for _ in 0..8 {
            node.maintain_account_channels(&mut work).await;
        }
        assert!(
            work.settled.contains_key(deferred.as_bytes()),
            "removing the hold must recover retained work"
        );
        assert!(work.input.is_some());
    }

    #[tokio::test]
    async fn invisible_cached_group_routes_do_not_hydrate_stamp_inputs() {
        let group = Group::new().await;
        let node = &group.nodes[0];
        let peer = &group.nodes[1];
        let address = node.routing_peer(&peer.user_id()).unwrap().addr;
        let channel = node
            .create_channel("cached authority", vec![peer.identity.public()])
            .await
            .unwrap();
        node.await_channel_metadata(channel).await.unwrap();
        node.configure_privacy(
            &group._dir.path().join("0"),
            "pw",
            &node.signed_announce("owner", 1),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        node.set_invisible(true).await.unwrap();
        *node.roster.lock().unwrap() = Roster::default();
        {
            let mut state = node.privacy.state.write().unwrap();
            let state = state.as_mut().unwrap();
            let proof = peer.signed_announce("cached member", address.port());
            state.proofs.record(&proof).unwrap();
            state.routes.record(&proof.public(), address.ip()).unwrap();
            for octet in 2..=8 {
                state
                    .routes
                    .record(
                        &proof.public(),
                        std::net::Ipv4Addr::new(127, 0, 0, octet).into(),
                    )
                    .unwrap();
            }
        }
        let reads = || node.channel_checkpoints.state_hydrations();
        let before = reads();
        let cached = node.routing_peers();
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].public, peer.identity.public());
        assert_eq!(cached[0].addr, address);
        let per_device = reads() - before;
        assert!(
            per_device > 0,
            "cached fallback needs genuine group authority"
        );
        let before = reads();
        assert!(node.group_member(&peer.identity.public()).unwrap());
        assert_eq!(
            reads() - before,
            per_device,
            "one membership decision per device"
        );

        let live = peer.signed_announce("live member", address.port());
        let live_ip = "127.0.0.9".parse().unwrap();
        node.roster
            .lock()
            .unwrap()
            .update(&live, live_ip, &node.user_id());
        let before = reads();
        let merged = node.routing_peers();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].addr.ip(), live_ip);
        assert_eq!(
            reads(),
            before,
            "a shadowed cache entry cannot require a checkpoint"
        );
        node.roster.lock().unwrap().forget(&peer.identity.public());
        let before = reads();
        assert_eq!(node.routing_peer(&peer.user_id()).unwrap().addr, address);
        assert_eq!(
            reads() - before,
            per_device,
            "fallback must recheck authority"
        );
        let counts = (
            node.channel_checkpoints.projection_hydrations(),
            node.channel_checkpoints.state_hydrations(),
        );
        let work = ChannelAccountMaintenance::default();
        let input = work.input(node).await.unwrap();
        for _ in 0..8 {
            assert_eq!(work.input(node).await.unwrap(), input);
        }
        assert_eq!(
            (
                node.channel_checkpoints.projection_hydrations(),
                node.channel_checkpoints.state_hydrations()
            ),
            counts,
            "a scheduling stamp must not authorize raw cached hints"
        );
    }

    #[tokio::test]
    async fn account_maintenance_resolves_live_and_cached_members_in_one_pass() {
        let group = Group::new().await;
        let node = &group.nodes[0];
        let first = &group.nodes[1];
        let second = &group.nodes[3];
        let channel = node
            .create_channel(
                "shared routes",
                vec![first.identity.public(), second.identity.public()],
            )
            .await
            .unwrap();
        node.await_channel_metadata(channel).await.unwrap();
        node.configure_privacy(
            &group._dir.path().join("0"),
            "pw",
            &node.signed_announce("owner", 1),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        node.set_invisible(true).await.unwrap();
        *node.roster.lock().unwrap() = Roster::default();
        {
            let mut state = node.privacy.state.write().unwrap();
            let state = state.as_mut().unwrap();
            for peer in [first, second] {
                let proof = peer.signed_announce("cached member", 47475);
                state.proofs.record(&proof).unwrap();
                state
                    .routes
                    .record(&proof.public(), Ipv4Addr::LOCALHOST.into())
                    .unwrap();
            }
        }
        assert!(!node.known_account_allowed(&first.identity.public()));
        assert!(!node.known_account_allowed(&second.identity.public()));
        let reads = || node.channel_checkpoints.state_hydrations();
        let before = reads();
        let peers = node.account_maintenance_peers().unwrap();
        assert_eq!(reads() - before, 1, "share the signed membership read");
        assert_eq!(peers.len(), 2);
        for peer in [first, second] {
            assert!(peers.iter().any(|p| p.public == peer.identity.public()));
        }

        // The live relay shadows its old cached route. The unrelated device
        // shares an account with first but has no group grant of its own.
        let relay = Announce::new_post_office_with_account(
            &second.identity,
            &second.account,
            "relay",
            47476,
        );
        let other = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &first.account,
            "non-member",
            47477,
        );
        {
            let mut roster = node.roster.lock().unwrap();
            for proof in [&relay, &other] {
                roster.update(proof, Ipv4Addr::LOCALHOST.into(), &node.user_id());
            }
        }
        let before = reads();
        let peers = node.account_maintenance_peers().unwrap();
        assert_eq!(reads() - before, 1);
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].public, first.identity.public());

        node.roster
            .lock()
            .unwrap()
            .forget(&second.identity.public());
        let before = reads();
        let peers = node.account_maintenance_peers().unwrap();
        assert_eq!(reads() - before, 1);
        assert_eq!(peers.len(), 2, "check the fallback again after eviction");
        assert!(peers.iter().any(|p| p.public == second.identity.public()));
    }

    #[tokio::test]
    async fn unselected_cached_peer_cannot_retain_an_expired_maintenance_deadline() {
        let group = Group::new().await;
        let node = &group.nodes[0];
        let peer = node.routing_peer(&group.nodes[3].user_id()).unwrap();
        let mut work = ChannelAccountMaintenance::default();
        let value = work.capability(&peer, node.privacy.generation.load(Ordering::Acquire));
        value.supported = true;
        value.probe_at = Instant::now() - RETRY;
        value.binding_poll_at = Instant::now() - RETRY;
        // The cached capability predates the current absence of a shared grant.
        assert!(!node.group_member(&peer.public).unwrap());
        for _ in 0..4 {
            node.maintain_account_channels(&mut work).await;
        }
        assert!(
            work.peers.is_empty(),
            "unselected full identities must retire their deadlines"
        );
        assert!(
            work.deadline().saturating_duration_since(Instant::now()) >= Duration::from_secs(290)
        );
    }

    #[tokio::test]
    async fn semantic_maintenance_invalidation_preserves_failed_inventory_cooldowns() {
        let group = Group::new().await;
        let node = &group.nodes[1];
        let peer = node.routing_peer(&group.nodes[2].user_id()).unwrap();
        let mut work = ChannelAccountMaintenance::default();
        let value = work.capability(&peer, node.privacy.generation.load(Ordering::Acquire));
        value.supported = true;
        value.probe_at = Instant::now() + REFRESH;
        value.poll_at = Instant::now() + RETRY;
        value.binding_poll_at = Instant::now() + RETRY;
        value.poll_failed = true;
        value.binding_failed = true;
        let deadlines = (value.poll_at, value.binding_poll_at);
        work.observed_input = Some(work.input(node).await.unwrap());
        work.input = work.observed_input;
        work.run_at = Some(Instant::now() + REFRESH);
        node.privacy
            .projection_revision
            .fetch_add(1, Ordering::SeqCst);
        node.maintain_account_channels(&mut work).await;
        let value = &work.peers[&peer.public.user_id()];
        assert_eq!(
            (value.poll_at, value.binding_poll_at),
            deadlines,
            "semantic changes cannot erase a failed exchange's cooldown"
        );
        assert!(value.poll_failed && value.binding_failed);
    }

    #[test]
    fn account_migration_consent_survives_reopen_and_never_rebinds_account_or_full_device() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consent.log");
        let account = Account::generate().public().ed25519_pub;
        let identity = DeviceIdentity::generate();
        let channel = crate::channel::new_channel_id();
        let root = crate::eventlog::EventId::new([9; 32]);
        {
            let mut store =
                ChannelMigrationStore::open(&path, "pw", account, &identity.public()).unwrap();
            store.authorize(vec![(channel, root)]).unwrap();
        }
        let store = ChannelMigrationStore::open(&path, "pw", account, &identity.public()).unwrap();
        assert!(store.permits(channel, root));
        drop(store);
        let foreign = DeviceIdentity::generate();
        let foreign_store =
            ChannelMigrationStore::open(&path, "pw", account, &foreign.public()).unwrap();
        assert!(
            !foreign_store.permits(channel, root),
            "a restored marker never authorizes a different device"
        );
        drop(foreign_store);
        assert!(
            ChannelMigrationStore::open(
                &path,
                "pw",
                Account::generate().public().ed25519_pub,
                &identity.public()
            )
            .is_err()
        );
        let adopted = ChannelMigrationStore::open(
            &dir.path().join("different-account.log"),
            "pw",
            Account::generate().public().ed25519_pub,
            &identity.public(),
        )
        .unwrap();
        assert!(
            !adopted.permits(channel, root),
            "account adoption opens an uninitialized account-scoped consent store"
        );
    }
    #[tokio::test]
    async fn account_maintenance_initial_cutover_uses_current_noise_binding_not_forged_udp_or_historical_guess()
     {
        let group = Group::new().await;
        let owner = &group.nodes[0];
        let source = &group.nodes[1];
        let channel = owner
            .create_channel(
                "new account commitment",
                vec![source.identity.public(), group.nodes[3].identity.public()],
            )
            .await
            .unwrap();
        let peer = owner.routing_peer(&source.user_id()).unwrap();
        let attacker = Account::generate();
        let forged = Announce::new_with_account(
            &source.identity,
            &attacker,
            "stolen Ed claim",
            peer.addr.port(),
        );
        owner
            .roster
            .lock()
            .unwrap()
            .update(&forged, peer.addr.ip(), &owner.user_id());
        let mut work = ChannelAccountMaintenance::default();
        for _ in 0..12 {
            owner.maintain_account_channels(&mut work).await;
        }
        assert!(
            owner
                .account_group_projection(channel)
                .unwrap()
                .authority
                .current_event()
                .is_none(),
            "matching Noise full keys must not authenticate a DIFFERENT UDP account certificate"
        );
        let current = Announce::new_with_account(
            &source.identity,
            &source.account,
            "legitimate current binding",
            peer.addr.port(),
        );
        owner
            .roster
            .lock()
            .unwrap()
            .update(&current, peer.addr.ip(), &owner.user_id());
        assert!(
            owner
                .roster
                .lock()
                .unwrap()
                .historical_announcement(&source.identity.public())
                .is_none(),
            "legacy history is intentionally ambiguous"
        );
        for _ in 0..12 {
            owner.maintain_account_channels(&mut work).await;
        }
        let projection = owner.account_group_projection(channel).unwrap();
        assert!(
            projection.authority.current_event().is_some(),
            "explicit owner/new-creation consent can choose a NEW authenticated current account binding"
        );
        assert!(
            projection
                .authority
                .grants()
                .iter()
                .any(|grant| grant.original.public() == source.identity.public()
                    && grant.original.account_id() == Some(source.account_id()))
        );
        assert!(
            !projection
                .authority
                .grants()
                .iter()
                .any(|grant| grant.original.account_id() == Some(attacker.account_id()))
        );
    }
    #[test]
    fn account_receive_refresh_is_bounded_preserves_routine_unread_and_ignores_equal_or_older_positions()
     {
        let author = DeviceIdentity::generate().public();
        let recipient = DeviceIdentity::generate().public();
        let mut distribution = ReceiveDistribution {
            author: author.clone(),
            epoch: 1,
            distribution: crate::channel::sender_key::SenderKeyDistribution {
                chain_key: [7; 32],
                n: 0,
            },
        };
        let mut shipped = BTreeMap::new();
        assert!(
            snapshot_needed(&distribution, &recipient, &shipped, false),
            "missing author is immediately bootstrapped even during refresh cooldown"
        );
        shipped.insert(author.user_id(), 0);
        assert!(
            !snapshot_needed(&distribution, &recipient, &shipped, true),
            "unchanged snapshots never form heartbeat traffic"
        );
        distribution.distribution.n = crate::channel::sender_key::MAX_SKIP;
        assert!(
            !snapshot_needed(&distribution, &recipient, &shipped, true),
            "routine unread within ratchet window is left to ordinary replay"
        );
        distribution.distribution.n += 1;
        assert!(
            !snapshot_needed(&distribution, &recipient, &shipped, false),
            "long-gap repair obeys bounded refresh cadence"
        );
        assert!(snapshot_needed(&distribution, &recipient, &shipped, true));
        shipped.insert(author.user_id(), distribution.distribution.n);
        assert!(!snapshot_needed(&distribution, &recipient, &shipped, true));
        distribution.distribution.n -= 1;
        assert!(
            !snapshot_needed(&distribution, &recipient, &shipped, true),
            "older replays cannot restart a key refresh loop"
        );
    }
}
