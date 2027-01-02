//! Owned participant producers shared by desktop and headless hosts.
//! Preparation binds resources without spawning work; launch is synchronous so
//! hosts can perform their final session authorization around it.
use super::{Node, runtime_work::RuntimeWork, serving::FilePullCoverage};
use crate::discovery::roster::participant_addresses;
use crate::discovery::service::{
    RoutedDiscovery, SharedAnnounce, shared_announce, spawn_discovery_with_network_changes,
    spawn_routed_listener, swap_announce,
};
use crate::discovery::{DiscoveryVisibility, candidates::CandidateSource};
use crate::storage::work_summary::{Activity, activity};
use crate::transport::net::{discovery_socket, routed_ipv6_socket};
use std::{sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::Notify,
    task::{JoinHandle, JoinSet},
};

pub(super) const FILE_PULL_INTERVAL_SECS: u64 = 3;
pub(super) const FILE_REPAIR_INTERVAL_SECS: u64 = 300;

// Shared wait semantics. Only the receive owner reports receive wakeups.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum AttachmentWake {
    Deadline,
    Signal,
    Network,
    Availability,
    Channel,
    Route,
}

/// A route observation earns a pass immediately. It cannot restart the
/// retry sequence for every blocked attachment, or postpone an earlier turn.
struct FileReceiveClock {
    delay: Duration,
    deadline: Option<tokio::time::Instant>,
}

impl Default for FileReceiveClock {
    fn default() -> Self {
        Self {
            delay: Duration::from_secs(FILE_PULL_INTERVAL_SECS),
            deadline: None,
        }
    }
}

impl FileReceiveClock {
    fn arm(
        &mut self,
        now: tokio::time::Instant,
        wait: Duration,
        pending: bool,
        fresh: bool,
    ) -> tokio::time::Instant {
        let next = now + wait;
        if !pending {
            *self = Self::default();
            return next;
        }
        // A route may interrupt even the first 500 ms publication retry.
        // Local preparation and new demand may always bring the turn forward.
        if let Some(armed) = self.deadline
            && armed <= next
            && !fresh
        {
            return armed;
        }
        self.deadline = Some(next);
        self.delay = if fresh {
            Duration::from_secs(FILE_PULL_INTERVAL_SECS)
        } else {
            (wait * 2).min(Duration::from_secs(FILE_REPAIR_INTERVAL_SECS))
        };
        next
    }

    fn after_pull(&mut self, coverage: FilePullCoverage, now: tokio::time::Instant) {
        // Only a route interruption leaves a deadline armed. A busy worker
        // or a partial page may not have seen the returning sender yet.
        let Some(deadline) = self.deadline.as_mut() else {
            return;
        };
        match coverage {
            FilePullCoverage::AllCandidates => activity(Activity::ReceiveCovered),
            FilePullCoverage::Partial => {
                activity(Activity::ReceivePartial);
                // Bring just this repair forward. Resetting delay here would
                // replay the entire fast retry sequence after every partial page.
                *deadline = (*deadline).min(now + Duration::from_secs(FILE_PULL_INTERVAL_SECS));
            }
        }
    }

    fn woke(&mut self, wake: AttachmentWake) {
        match wake {
            AttachmentWake::Route => {}
            AttachmentWake::Deadline => self.deadline = None,
            _ => *self = Self::default(),
        }
    }
}

// Scheduling evidence only. Actual file admission keeps current consent and
// transport authority checks; ordinary lease renewals do not represent new work.
#[derive(Clone)]
pub(super) struct FilePullPeer {
    public: crate::identity::device::PublicIdentity,
    account: Option<String>,
    post_office: bool,
    routes: crate::discovery::roster::SchedulingEndpoints,
    scheduled_until: Option<std::time::Instant>,
}
impl FilePullPeer {
    pub(super) fn observe(
        peer: &crate::discovery::roster::PeerRecord,
        now: std::time::Instant,
    ) -> Self {
        Self {
            public: peer.public.clone(),
            account: peer.account_id.clone(),
            post_office: peer.post_office,
            routes: peer.scheduling_endpoints(),
            scheduled_until: peer.scheduling_deadline(now),
        }
    }
    fn changes_peer(&self, next: &Self, now: std::time::Instant) -> bool {
        self.public != next.public
            || self.account != next.account
            || self.post_office != next.post_office
            || (self.scheduled_until.is_none_or(|at| at <= now)
                && next.scheduled_until.is_some_and(|at| at > now))
    }

    pub(super) fn changes_work(&self, next: &Self, now: std::time::Instant) -> bool {
        self.changes_peer(next, now) || self.routes != next.routes
    }

    fn changes_download(&self, next: &Self, now: std::time::Instant) -> bool {
        self.changes_peer(next, now)
            || (self.routes != next.routes
                && (self.post_office
                    || participant_addresses(&self.routes) != participant_addresses(&next.routes)))
    }
}

#[derive(Clone, Copy)]
enum AttachmentLane {
    Receive,
    OfficesOnly,
    GroupDelivery,
}

pub(super) struct AttachmentRoster {
    lane: AttachmentLane,
    snapshot: Vec<FilePullPeer>,
}

impl AttachmentRoster {
    pub(super) fn watch_downloads(&mut self, pending: bool) {
        self.lane = if pending {
            AttachmentLane::Receive
        } else {
            // Plain custody withdrawals can still be waiting for an office.
            AttachmentLane::OfficesOnly
        };
    }

    fn replace(&mut self, next: Vec<FilePullPeer>, now: std::time::Instant) -> bool {
        let previous = std::mem::replace(&mut self.snapshot, next);
        let relevant = |peer: &&FilePullPeer| {
            !matches!(self.lane, AttachmentLane::OfficesOnly) || peer.post_office
        };
        let mut old = previous.iter().filter(relevant);
        // Compare only the routes this worker can use. Keep every observation
        // for the next lease transition, including ignored heartbeats.
        for peer in self.snapshot.iter().filter(relevant) {
            let Some(prior) = old.next() else {
                return true;
            };
            let changed = match self.lane {
                AttachmentLane::Receive => prior.changes_download(peer, now),
                AttachmentLane::OfficesOnly | AttachmentLane::GroupDelivery => {
                    prior.changes_work(peer, now)
                }
            };
            if changed {
                return true;
            }
        }
        old.next().is_some()
    }
}

impl Node {
    pub(super) fn file_pull_peers(&self) -> AttachmentRoster {
        AttachmentRoster {
            lane: AttachmentLane::Receive,
            snapshot: self.attachment_peers(),
        }
    }

    fn attachment_peers(&self) -> Vec<FilePullPeer> {
        let now = std::time::Instant::now();
        let mut snapshot: Vec<_> = self
            .roster
            .lock()
            .expect("roster lock")
            .peer_records()
            .map(|peer| FilePullPeer::observe(peer, now))
            .collect();
        snapshot.sort_unstable_by_key(|peer| (peer.public.ed25519_pub, peer.public.x25519_pub));
        snapshot
    }

    pub(super) fn capture_file_repair(
        &self,
        roster: &mut tokio::sync::watch::Receiver<u64>,
        peers: &mut AttachmentRoster,
    ) {
        // A new authenticated endpoint can signal repair before publishing
        // its roster change. Mark first, then snapshot under the roster lock:
        // the upcoming pull covers that route, while later changes stay armed.
        roster.mark_unchanged();
        peers.snapshot = self.attachment_peers();
        activity(Activity::ReceiveRepair);
    }

    pub(super) async fn wait_for_file_pull(
        &self,
        network: &mut tokio::sync::watch::Receiver<u64>,
        roster: &mut tokio::sync::watch::Receiver<u64>,
        available: &mut tokio::sync::watch::Receiver<u64>,
        channels: &mut tokio::sync::broadcast::Receiver<crate::eventlog::ConversationId>,
        peers: &mut AttachmentRoster,
        deadline: tokio::time::Instant,
    ) -> AttachmentWake {
        let wake = self
            .wait_for_attachment_work(network, roster, available, channels, peers, deadline)
            .await;
        activity(match wake {
            AttachmentWake::Deadline => Activity::ReceiveDue,
            AttachmentWake::Signal => Activity::ReceiveSignal,
            AttachmentWake::Network => Activity::ReceiveNetwork,
            AttachmentWake::Availability => Activity::ReceiveAvailable,
            AttachmentWake::Channel => Activity::ReceiveChannel,
            AttachmentWake::Route => Activity::ReceiveRoute,
        });
        wake
    }

    // Group delivery ranks offices by their introductions. Downloads contact
    // participants directly and observe actual office routes independently.
    async fn wait_for_attachment_work(
        &self,
        network: &mut tokio::sync::watch::Receiver<u64>,
        roster: &mut tokio::sync::watch::Receiver<u64>,
        available: &mut tokio::sync::watch::Receiver<u64>,
        channels: &mut tokio::sync::broadcast::Receiver<crate::eventlog::ConversationId>,
        peers: &mut AttachmentRoster,
        deadline: tokio::time::Instant,
    ) -> AttachmentWake {
        let notify = match peers.lane {
            AttachmentLane::Receive | AttachmentLane::OfficesOnly => &self.file_pull_notify,
            AttachmentLane::GroupDelivery => &self.group_file_notify,
        };
        let mut channels_open = true;
        loop {
            tokio::select! {
                _ = notify.notified() => return AttachmentWake::Signal,
                _ = network.changed() => return AttachmentWake::Network,
                _ = available.changed() => return AttachmentWake::Availability,
                event = channels.recv(), if channels_open => {
                    match event {
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => return AttachmentWake::Channel,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => channels_open = false,
                    }
                },
                _ = roster.changed() => {
                    if peers.replace(self.attachment_peers(), std::time::Instant::now()) {
                        return AttachmentWake::Route;
                    }
                },
                _ = tokio::time::sleep_until(deadline) => return AttachmentWake::Deadline,
            }
        }
    }
    /// The ordinary participant owner for accepted attachment recovery and local media.
    pub(super) async fn run_file_receive_recovery(self: Arc<Self>) {
        let node = self;
        let mut network = node.network_changes.subscribe();
        let mut roster = node
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .subscribe_changes();
        let mut available = node.subscribe_sibling_availability();
        let mut channels = node.subscribe_channel_changes();
        let mut peers = node.file_pull_peers();
        let mut clock = FileReceiveClock::default();
        let mut demand = node.file_download_demand.borrow().generation;
        let mut repairs = node
            .roster
            .lock()
            .expect("roster lock")
            .subscribe_direct_repairs();
        loop {
            let Some(permit) = node.runtime_work.admit() else {
                break;
            };
            // This pass sees prior routes. Retain any recovery that races the
            // pull, even if presence and the endpoint set stay unchanged.
            repairs.mark_unchanged();
            // A demand arriving during this pass belongs to the next one.
            // Progress, roster and timer wakes cannot renew this credit.
            let generation = node.file_download_demand.borrow().generation;
            let fresh = generation != demand;
            demand = generation;
            let receiving = Arc::clone(&node);
            // The blocking owner destroys captured Node references
            // before releasing retirement admission, including when
            // the awaiting producer is cancelled.
            if let Err(error) = permit
                .spawn_blocking(move || {
                    receiving.retry_file_receives();
                    if let Err(error) = receiving.maintain_media() {
                        log::warn!("media maintenance deferred: {error}");
                    }
                })
                .await
            {
                log::warn!("file receive worker failed: {error}");
            }
            tokio::select! {
                coverage = node.pull_pending_files_in_runtime() => clock.after_pull(coverage, tokio::time::Instant::now()),
                _ = network.changed() => { activity(Activity::ReceiveNetwork); clock.woke(AttachmentWake::Network); continue; },
            }
            let (wait, pending) = node.file_pull_schedule(clock.delay, fresh);
            let deadline = clock.arm(tokio::time::Instant::now(), wait, pending, fresh);
            peers.watch_downloads(pending);
            let wake = tokio::select! {
                _ = repairs.changed(), if pending => {
                    node.capture_file_repair(&mut roster, &mut peers);
                    AttachmentWake::Route
                },
                wake = node.wait_for_file_pull(
                    &mut network,
                    &mut roster,
                    &mut available,
                    &mut channels,
                    &mut peers,
                    deadline,
                ) => wake,
            };
            clock.woke(wake);
        }
    }

    pub(super) fn group_file_schedule(&self) -> (Duration, bool) {
        let pending = self.group_file_work_pending();
        let wait = Duration::from_secs(if pending {
            FILE_PULL_INTERVAL_SECS
        } else {
            FILE_REPAIR_INTERVAL_SECS
        });
        (
            self.group_file_retry_delay()
                .map_or(wait, |retry| wait.min(retry)),
            pending,
        )
    }

    /// Observe retained work after a pull before scheduling this producer's wait.
    pub(super) fn file_pull_schedule(&self, delay: Duration, fresh: bool) -> (Duration, bool) {
        let (downloading, preparing) = {
            let files = self.files.lock().expect("files lock");
            match files.download_schedule() {
                Ok(work) => (work.pending, work.preparing),
                Err(error) => {
                    log::warn!("download scheduling observation failed: {error}");
                    (true, false)
                }
            }
        };
        let local = preparing
            || self.pending_channel_file().is_some()
            || self.media_maintenance_pending().unwrap_or_else(|error| {
                log::warn!("media scheduling observation failed: {error}");
                false
            });
        let pending = downloading || local;
        let wait = if fresh && downloading {
            // Offer acceptance can race the sender publishing its signed chunks.
            // Move only the first repair forward, using the existing worker.
            delay.min(Duration::from_millis(500))
        } else if local {
            delay.min(Duration::from_secs(FILE_PULL_INTERVAL_SECS))
        } else if pending {
            delay.clamp(
                Duration::from_secs(FILE_PULL_INTERVAL_SECS),
                Duration::from_secs(FILE_REPAIR_INTERVAL_SECS),
            )
        } else {
            delay.max(Duration::from_secs(FILE_REPAIR_INTERVAL_SECS))
        };
        (wait, pending)
    }
}

// Keep the disclosure observation boundary explicit: its invalidation belongs
// to the source refresh decision, not to a later publication or probe.
pub(super) async fn observe_candidate_disclosure(
    changes: &mut tokio::sync::watch::Receiver<u64>,
    observe: impl std::future::Future<Output = bool>,
) -> bool {
    changes.borrow_and_update();
    observe.await
}

/// Network inventory supplied by the host; identity and roster come from Node.
pub struct ParticipantConfig {
    /// UDP discovery port; zero asks the OS to assign a port owned by this participant.
    pub discovery_port: u16,
    pub candidate_source: Option<Arc<dyn CandidateSource>>,
}

/// Bound resources with no running producers. Dropping releases the listener.
pub struct PreparedParticipant {
    node: Arc<Node>,
    listener: TcpListener,
    visibility: Arc<DiscoveryVisibility>,
    socket: Arc<UdpSocket>,
    socket_v6: Option<Arc<UdpSocket>>,
    routed: Arc<RoutedDiscovery>,
    config: ParticipantConfig,
    tcp_port: u16,
}

impl PreparedParticipant {
    pub fn prepare(
        node: Arc<Node>,
        listener: TcpListener,
        visibility: Arc<DiscoveryVisibility>,
        config: ParticipantConfig,
    ) -> std::io::Result<Self> {
        Self::prepare_with_discovery_socket(node, listener, visibility, config, None)
    }

    pub(super) fn prepare_with_discovery_socket(
        node: Arc<Node>,
        listener: TcpListener,
        visibility: Arc<DiscoveryVisibility>,
        mut config: ParticipantConfig,
        socket: Option<UdpSocket>,
    ) -> std::io::Result<Self> {
        let tcp_port = listener.local_addr()?.port();
        let socket = Arc::new(match socket {
            Some(socket) => socket,
            None => discovery_socket(config.discovery_port)?,
        });
        // Retain the bound endpoint rather than the request (which may be zero).
        // Both address families and every producer must use this same owned port.
        config.discovery_port = socket.local_addr()?.port();
        let socket_v6 = routed_ipv6_socket(config.discovery_port).ok().map(Arc::new);
        let routed = Arc::new(RoutedDiscovery::new({
            let node = Arc::clone(&node);
            Arc::new(move |nonce, announce| node.signed_discovery_response(nonce, announce))
        }));
        Ok(Self {
            node,
            listener,
            visibility,
            socket,
            socket_v6,
            routed,
            config,
            tcp_port,
        })
    }

    /// Desktop and mobile account hosts pull private sign-in updates even
    /// with history disabled. The participant owns exactly one access worker
    /// and retires it before the host reopens or releases profile storage.
    pub fn launch_with_account_access(self, display_name: &str) -> ParticipantRuntime {
        let mut participant = self.launch(display_name);
        let node = Arc::clone(&participant.node);
        participant.register_host_task(tokio::spawn(node.run_account_access_loop()));
        participant
    }

    /// Launch only after the host has initialized Node privacy and authorized use.
    pub fn launch(self, display_name: &str) -> ParticipantRuntime {
        let Self {
            node,
            listener,
            visibility,
            socket,
            socket_v6,
            routed,
            config,
            tcp_port,
        } = self;
        let discovery_port = config.discovery_port;
        let candidate_source = config.candidate_source;
        let roster = Arc::clone(&node.roster);
        let self_uid = node.identity.public().user_id();
        let current_announce = node.signed_announce(display_name, tcp_port);
        let _ = node.update_presence(&current_announce);
        let announce = shared_announce(&current_announce);
        let discovery_trigger = Arc::new(Notify::new());
        let candidate_refresh = Arc::new(Notify::new());
        let mut tasks: Vec<JoinHandle<()>> = Vec::new();
        let discovery = spawn_discovery_with_network_changes(
            Arc::clone(&socket),
            Arc::clone(&roster),
            Arc::clone(&announce),
            self_uid.clone(),
            discovery_port,
            Some(Arc::clone(&discovery_trigger)),
            Arc::clone(&visibility),
            Some(Arc::clone(&routed)),
            Some(node.network_changes.clone()),
        );
        #[cfg(test)]
        let ambient_discovery_ids = discovery.ambient_ids();
        #[cfg(test)]
        let ambient_discovery_first_polls = discovery.ambient_first_polls();
        tasks.extend(discovery.into_handles());
        if let Some(socket_v6) = socket_v6.as_ref() {
            tasks.push(spawn_routed_listener(
                Arc::clone(socket_v6),
                Arc::clone(&roster),
                Arc::clone(&announce),
                self_uid.clone(),
                discovery_port,
                Arc::clone(&visibility),
                Arc::clone(&routed),
            ));
        }
        let discovery_health = tasks.iter().map(JoinHandle::abort_handle).collect();
        if let Some(source) = candidate_source {
            let socket = Arc::clone(&socket);
            let socket_v6 = socket_v6.clone();
            let visibility = Arc::clone(&visibility);
            let routed = Arc::clone(&routed);
            let trigger = Arc::clone(&candidate_refresh);
            // Subscribe before the first snapshot. Changes during source/probe
            // work retain one follow-up instead of depending on a Notify waiter.
            let mut network = node.network_changes.subscribe();
            let mut disclosure = visibility.subscribe_changes();
            let mut topology = source.subscribe_changes();
            tasks.push(tokio::spawn(async move {
                use futures_util::FutureExt;
                let mut probes = tokio::time::interval(Duration::from_secs(5));
                probes.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                probes.tick().await; // Startup refresh already sends the first probes.
                let mut refresh = true;
                let mut refresh_at = tokio::time::Instant::now();
                let mut hints = Vec::new();
                loop {
                    refresh |= trigger.notified().now_or_never().is_some()
                        || network.has_changed().unwrap_or(false)
                        || disclosure.has_changed().unwrap_or(false);
                    if let Some(changes) = topology.as_ref() {
                        match changes.has_changed() {
                            Ok(changed) => refresh |= changed,
                            Err(_) => {
                                topology = None;
                                refresh = true;
                            }
                        }
                    }
                    if refresh {
                        // Capture all pending demand before the first visibility
                        // await. Any later change must retain another turn.
                        let _ = trigger.notified().now_or_never();
                        network.borrow_and_update();
                        if let Some(changes) = topology.as_mut() {
                            changes.borrow_and_update();
                        }
                    }
                    let allowed = if refresh {
                        observe_candidate_disclosure(&mut disclosure, visibility.routed_allowed())
                            .await
                    } else {
                        visibility.routed_allowed().await
                    };
                    if refresh {
                        if allowed {
                            if let Ok(candidates) =
                                tokio::time::timeout(Duration::from_secs(3), source.snapshot())
                                    .await
                            {
                                let mut unique = std::collections::HashSet::new();
                                hints = candidates
                                    .into_iter()
                                    .filter(|addr| unique.insert(*addr))
                                    .take(256)
                                    .collect();
                            }
                            // An outer timeout retains only address hints, never
                            // presence or authority. A successful empty read clears.
                        } else {
                            hints.clear();
                        }
                        refresh_at = tokio::time::Instant::now() + Duration::from_secs(300);
                        // This refresh already sends current probes; discard any
                        // overdue idle tick instead of duplicating that sweep.
                        probes.reset();
                    }
                    if allowed {
                        for endpoint in &hints {
                            if !visibility.routed_allowed().await {
                                break;
                            }
                            if let Some(sender) = match endpoint {
                                std::net::SocketAddr::V4(_) => Some(&socket),
                                std::net::SocketAddr::V6(_) => socket_v6.as_ref(),
                            } {
                                let _ = visibility
                                    .with_routed_send(routed.probe(sender, *endpoint))
                                    .await;
                            }
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                    }
                    refresh = false;
                    tokio::select! {
                        _ = probes.tick(), if allowed && !hints.is_empty() => {},
                        _ = tokio::time::sleep_until(refresh_at) => refresh = true,
                        _ = trigger.notified() => refresh = true,
                        change = network.changed() => {
                            if change.is_err() { return; }
                            refresh = true;
                        },
                        change = disclosure.changed() => {
                            if change.is_err() { return; }
                            refresh = true;
                        },
                        change = async {
                            match topology.as_mut() {
                                Some(changes) => changes.changed().await,
                                None => std::future::pending().await,
                            }
                        } => {
                            if change.is_err() { topology = None; }
                            refresh = true;
                        },
                    }
                }
            }));
        }

        tasks.push(tokio::spawn(Arc::clone(&node).run_accept_loop(listener)));
        {
            let node = Arc::clone(&node);
            tasks.push(tokio::spawn(node.run_private_route_probes()));
        }
        {
            let node = Arc::clone(&node);
            tasks.push(tokio::spawn(Arc::clone(&node).run_peer_mailbox()));
            if node.public_mailbox.get().is_some() {
                tasks.push(tokio::spawn(Arc::clone(&node).run_public_mailbox()));
            }
            tasks.push(tokio::spawn(node.run_post_office_drains()));
        }
        {
            let node = Arc::clone(&node);
            tasks.push(tokio::spawn(node.run_bridge_directory()));
        }
        use crate::storage::work_summary::DbOwner;
        tasks.push(tokio::spawn(
            DbOwner::FileReceive.scope(Arc::clone(&node).run_file_receive_recovery()),
        ));

        {
            let node = Arc::clone(&node);
            tasks.push(tokio::spawn(DbOwner::GroupFile.scope(async move {
                let mut network = node.network_changes.subscribe();
                let mut roster = node.subscribe_roster_changes();
                let mut available = node.subscribe_sibling_availability();
                let mut channels = node.subscribe_channel_changes();
                let mut files = node.group_file_changes.subscribe();
                let mut peers = AttachmentRoster { lane: AttachmentLane::GroupDelivery, snapshot: node.attachment_peers() };
                loop {
                    if node.runtime_work.is_closed() {
                        break;
                    }
                    tokio::select! {
                        _ = node.retry_group_file_delivery() => {},
                        _ = network.changed() => continue,
                    }
                    let (wait, _) = node.group_file_schedule();
                    tokio::select! {
                        _ = node.wait_for_attachment_work(
                            &mut network, &mut roster,
                            &mut available, &mut channels, &mut peers, tokio::time::Instant::now() + wait,
                        ) => {},
                        _ = files.changed() => {},
                    }
                }
            })));
        }

        ParticipantRuntime {
            node,
            announce,
            tcp_port,
            discovery_port,
            discovery_socket_v4: socket,
            discovery_socket_v6: socket_v6,
            routed_discovery: routed,
            visibility,
            discovery_trigger,
            candidate_refresh,
            discovery_health,
            tasks,
            graceful_host_tasks: Vec::new(),
            #[cfg(test)]
            ambient_discovery_ids,
            #[cfg(test)]
            ambient_discovery_first_polls,
        }
    }
}

/// Owns network producers and host tasks for one initialized Node.
/// Call stop before reopening its stores; Drop only requests cancellation.
pub struct ParticipantRuntime {
    node: Arc<Node>,
    announce: SharedAnnounce,
    tcp_port: u16,
    discovery_port: u16,
    discovery_socket_v4: Arc<UdpSocket>,
    discovery_socket_v6: Option<Arc<UdpSocket>>,
    routed_discovery: Arc<RoutedDiscovery>,
    pub(super) visibility: Arc<DiscoveryVisibility>,
    discovery_trigger: Arc<Notify>,
    candidate_refresh: Arc<Notify>,
    discovery_health: Vec<tokio::task::AbortHandle>,
    pub(super) tasks: Vec<JoinHandle<()>>,
    graceful_host_tasks: Vec<GracefulHostTask>,
    #[cfg(test)]
    ambient_discovery_ids: [tokio::task::Id; 3],
    #[cfg(test)]
    ambient_discovery_first_polls: Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(test)]
#[derive(Debug)]
pub(super) struct AmbientDiscoveryRetirement {
    pub first_polls: usize,
    pub removed: usize,
    pub joined: usize,
    pub failures: Vec<tokio::task::JoinError>,
}

#[cfg(test)]
async fn retire_named_ambient_discovery(
    tasks: &mut Vec<JoinHandle<()>>,
    health: &mut Vec<tokio::task::AbortHandle>,
    ids: &[tokio::task::Id; 3],
    first_polls: &std::sync::atomic::AtomicUsize,
) -> AmbientDiscoveryRetirement {
    let mut ambient = Vec::with_capacity(3);
    let mut retained = Vec::with_capacity(tasks.len());
    for task in tasks.drain(..) {
        if ids.contains(&task.id()) {
            ambient.push(task);
        } else {
            retained.push(task);
        }
    }
    *tasks = retained;
    for task in &ambient {
        task.abort();
    }
    health.retain(|task| !ambient.iter().any(|removed| removed.id() == task.id()));
    let mut report = AmbientDiscoveryRetirement {
        first_polls: first_polls.load(std::sync::atomic::Ordering::SeqCst),
        removed: ambient.len(),
        joined: 0,
        failures: Vec::new(),
    };
    // Every removed owner is awaited even if another producer panicked or an
    // expected task was absent. The caller checks the report after cleanup.
    for task in ambient {
        match task.await {
            Ok(()) => report.joined += 1,
            Err(error) if error.is_cancelled() => report.joined += 1,
            Err(error) => report.failures.push(error),
        }
    }
    report
}

struct GracefulHostTask {
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl ParticipantRuntime {
    #[cfg(test)]
    pub(super) fn discovery_trace(&self) -> &RoutedDiscovery {
        &self.routed_discovery
    }

    #[cfg(test)]
    pub(super) fn ambient_discovery_first_polls(&self) -> usize {
        self.ambient_discovery_first_polls
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Explicit loopback fixtures retain the listener and all TCP/delivery work.
    /// Abort every named ambient producer before the first join can yield.
    #[cfg(test)]
    pub(super) async fn retire_ambient_discovery_for_test(&mut self) -> AmbientDiscoveryRetirement {
        retire_named_ambient_discovery(
            &mut self.tasks,
            &mut self.discovery_health,
            &self.ambient_discovery_ids,
            &self.ambient_discovery_first_polls,
        )
        .await
    }

    /// Local discovery producer health; makes no claim about Internet or LAN reachability.
    pub fn discovery_available(&self) -> bool {
        self.discovery_health.iter().all(|task| !task.is_finished())
    }

    /// Adopt a host producer so retirement cancels and joins it too.
    pub fn register_host_task(&mut self, task: JoinHandle<()>) {
        self.tasks.retain(|task| !task.is_finished());
        self.tasks.push(task);
    }

    /// Register a producer that owns child tasks or other async cleanup. On
    /// retirement it receives shutdown and must join its children before exiting.
    /// Unlike an ordinary host task, stop waits for this cleanup without aborting it.
    pub fn register_graceful_host_task(
        &mut self,
        shutdown: tokio::sync::oneshot::Sender<()>,
        task: JoinHandle<()>,
    ) {
        self.graceful_host_tasks
            .retain(|owner| !owner.task.is_finished());
        self.graceful_host_tasks.push(GracefulHostTask {
            shutdown: Some(shutdown),
            task,
        });
    }

    pub fn blocking_work(&self) -> ParticipantWork {
        ParticipantWork(Arc::clone(&self.node.runtime_work))
    }

    pub fn listen_tcp_port(&self) -> u16 {
        self.tcp_port
    }
    pub fn discovery_port(&self) -> u16 {
        self.discovery_port
    }

    /// Update the signed presence and wake discovery, respecting Node privacy.
    pub fn set_display_name(&self, display_name: &str) -> std::io::Result<()> {
        let announce = self.node.signed_announce(display_name, self.tcp_port);
        self.node.update_presence(&announce)?;
        swap_announce(&self.announce, &announce);
        self.trigger_discovery();
        Ok(())
    }

    pub fn trigger_discovery(&self) {
        self.candidate_refresh.notify_one();
        self.discovery_trigger.notify_waiters();
    }

    /// Probe with the same privacy gate and IPv4/IPv6 socket policy as candidates.
    pub async fn probe_endpoint(&self, endpoint: std::net::SocketAddr) -> std::io::Result<()> {
        self.probe_endpoint_if(endpoint, |commit| commit()).await
    }

    pub async fn probe_endpoint_if(
        &self,
        endpoint: std::net::SocketAddr,
        authorize: impl FnMut(&mut dyn FnMut() -> std::io::Result<()>) -> std::io::Result<()> + Send,
    ) -> std::io::Result<()> {
        let socket = match endpoint {
            std::net::SocketAddr::V4(_) => &self.discovery_socket_v4,
            std::net::SocketAddr::V6(_) => self.discovery_socket_v6.as_ref().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::AddrNotAvailable, "IPv6 unavailable")
            })?,
        };
        let sent = self
            .visibility
            .with_routed_send(self.routed_discovery.probe_if(socket, endpoint, authorize))
            .await?
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "routed discovery is disabled",
                )
            })?;
        if sent {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "too many pending discovery queries",
            ))
        }
    }

    /// Close admission, cancel and join producers, then wait for admitted
    /// blocking work. Externally held Node handles remain the host's responsibility.
    pub async fn stop(mut self) {
        let prepared_retirement = self.node.retire_prepared_sync_views();
        self.node.clear_delivery_observations();
        for owner in &mut self.graceful_host_tasks {
            if let Some(shutdown) = owner.shutdown.take() {
                let _ = shutdown.send(());
            }
        }
        for task in &self.tasks {
            task.abort();
        }
        for task in std::mem::take(&mut self.tasks) {
            let _ = task.await;
        }
        for owner in std::mem::take(&mut self.graceful_host_tasks) {
            let _ = owner.task.await;
        }
        if let Some(retirement) = prepared_retirement {
            let _ = retirement.await;
        }
        self.node.runtime_work.drain().await;
        // Already-admitted producers may publish a prepared view after the
        // initial cache take. Retire their final cut after every writer joins;
        // Drop must not start fresh untracked storage cleanup after this barrier.
        if let Some(retirement) = self.node.retire_prepared_sync_views() {
            let _ = retirement.await;
        }
    }
}

impl Drop for ParticipantRuntime {
    fn drop(&mut self) {
        // Drop requests retirement; its admitted blocking owner keeps the actual
        // profile leases until cleanup ends even without an awaited shutdown.
        drop(self.node.retire_prepared_sync_views());
        self.node.clear_delivery_observations();
        for owner in &mut self.graceful_host_tasks {
            if let Some(shutdown) = owner.shutdown.take() {
                let _ = shutdown.send(());
            }
            owner.task.abort();
        }
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Blocking work admitted to the participant's retirement barrier. A permit is
/// held inside the closure even if its JoinSet or awaiting caller is cancelled.
#[derive(Clone)]
pub struct ParticipantWork(Arc<RuntimeWork>);
impl ParticipantWork {
    pub fn spawn<T: Send + 'static>(
        &self,
        tasks: &mut JoinSet<T>,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> bool {
        let Some(permit) = self.0.admit() else {
            return false;
        };
        tasks.spawn_blocking(move || {
            let _permit = permit;
            work()
        });
        true
    }
}

#[cfg(test)]
mod file_receive_clock_tests {
    use super::*;
    use tokio::time::Instant;

    fn interrupted_repairs(partial: bool) -> Vec<u64> {
        let start = Instant::now();
        let mut now = start;
        let mut clock = FileReceiveClock::default();
        let mut routes = 0;
        let mut deadlines = Vec::new();
        loop {
            let deadline = clock.arm(now, clock.delay, true, false);
            let route = start + Duration::from_secs(20 * (routes + 1));
            now = deadline.min(route);
            if now >= start + Duration::from_secs(900) {
                break;
            }
            if now == deadline {
                deadlines.push((now - start).as_secs());
                clock.woke(AttachmentWake::Deadline);
            } else {
                routes += 1;
                clock.woke(AttachmentWake::Route);
            }
            let coverage = if partial {
                FilePullCoverage::Partial
            } else {
                FilePullCoverage::AllCandidates
            };
            clock.after_pull(coverage, now);
        }
        assert_eq!(routes, 44);
        deadlines
    }

    #[test]
    fn route_passes_preserve_the_blocked_queue_deadline() {
        assert_eq!(
            interrupted_repairs(false),
            [3, 9, 21, 45, 93, 189, 381, 681]
        );
    }

    #[test]
    fn partial_route_passes_advance_one_repair_without_restarting_backoff() {
        let mut expected = vec![3, 9, 21];
        // The first route at 20s keeps the earlier 21s repair. Subsequent
        // unfinished inspections each bring just one repair forward.
        expected.extend((40..900).step_by(20).map(|route| route + 3));
        assert_eq!(interrupted_repairs(true), expected);
    }

    #[test]
    fn receive_repairs_respect_publication_local_work_and_partial_pages() {
        let now = Instant::now();
        let fast = Duration::from_millis(500);
        let normal = Duration::from_secs(3);
        let idle = Duration::from_secs(300);
        let mut clock = FileReceiveClock::default();
        let armed = clock.arm(now, idle, true, false);
        clock.woke(AttachmentWake::Route);
        clock.after_pull(FilePullCoverage::AllCandidates, now + normal);
        assert_eq!(clock.arm(now + normal, clock.delay, true, false), armed);
        clock.woke(AttachmentWake::Route);
        clock.after_pull(FilePullCoverage::Partial, now + normal);
        assert_eq!(clock.delay, idle);
        assert_eq!(
            clock.arm(now + normal, clock.delay, true, false),
            now + normal * 2
        );
        let fresh = now + normal * 2;
        clock.woke(AttachmentWake::Signal);
        assert_eq!(clock.arm(fresh, fast, true, true), fresh + fast);
        clock.woke(AttachmentWake::Route);
        clock.after_pull(FilePullCoverage::Partial, fresh + fast / 2);
        assert_eq!(
            clock.arm(fresh + fast / 2, normal, true, false),
            fresh + fast
        );
        clock.woke(AttachmentWake::Deadline);
        assert_eq!(clock.delay, normal);
        for change in [
            AttachmentWake::Channel,
            AttachmentWake::Availability,
            AttachmentWake::Network,
            AttachmentWake::Signal,
        ] {
            clock.arm(now, idle, true, false);
            clock.woke(change);
            assert!(clock.deadline.is_none());
            assert_eq!(clock.delay, normal);
        }
        clock.arm(now, idle, true, false);
        clock.woke(AttachmentWake::Route);
        assert_eq!(
            clock.arm(now + normal, normal, true, false),
            now + normal * 2
        );
        clock.woke(AttachmentWake::Route);
        assert_eq!(
            clock.arm(now + normal, idle, false, false),
            now + normal + idle
        );
        assert!(clock.deadline.is_none());
        assert_eq!(clock.delay, normal);
    }
}

#[cfg(test)]
mod ambient_retirement_tests {
    use super::*;

    #[tokio::test]
    async fn missing_named_task_and_panicked_producer_preserve_failure_and_join_other_owners() {
        let (entered, ready) = tokio::sync::oneshot::channel();
        let panicked = tokio::spawn(async move {
            let _ = entered.send(());
            panic!("owned ambient panic control");
        });
        let entered = ready.await;
        let cancelled = tokio::spawn(std::future::pending::<()>());
        let missing = tokio::spawn(std::future::pending::<()>());
        let unrelated = tokio::spawn(std::future::pending::<()>());
        let ids = [panicked.id(), cancelled.id(), missing.id()];
        let survivor_ids = [missing.id(), unrelated.id()];
        let mut health = vec![
            panicked.abort_handle(),
            cancelled.abort_handle(),
            missing.abort_handle(),
            unrelated.abort_handle(),
        ];
        let mut tasks = vec![panicked, cancelled, unrelated];
        let mut report = retire_named_ambient_discovery(
            &mut tasks,
            &mut health,
            &ids,
            &std::sync::atomic::AtomicUsize::new(0),
        )
        .await;
        let retained_ids: Vec<_> = tasks.iter().map(JoinHandle::id).collect();
        let health_ids: std::collections::HashSet<_> =
            health.iter().map(tokio::task::AbortHandle::id).collect();
        let unrelated_live = tasks.iter().all(|task| !task.is_finished());
        let missing_live = !missing.is_finished();
        for task in &tasks {
            task.abort();
        }
        missing.abort();
        let mut cleanup = Vec::new();
        for task in tasks {
            cleanup.push(task.await);
        }
        cleanup.push(missing.await);
        assert_eq!(report.removed, 2);
        assert_eq!(report.joined, 1);
        assert_eq!(report.failures.len(), 1);
        let failure = report.failures.pop().unwrap();
        assert!(failure.is_panic());
        let payload = failure.into_panic();
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
        assert_eq!(message, Some("owned ambient panic control"));
        assert!(entered.is_ok());
        assert_eq!(retained_ids, vec![survivor_ids[1]]);
        assert_eq!(health_ids, survivor_ids.into_iter().collect());
        assert!(unrelated_live && missing_live);
        assert!(
            cleanup
                .into_iter()
                .all(|result| result.is_err_and(|error| error.is_cancelled()))
        );
    }
}
