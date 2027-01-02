//! Serialized durable privacy decisions and authenticated disclosure boundaries.
use super::channel::checkpoint::{MembershipPage, MembershipQuery};
use super::peer_directory::PeerDirectory;
use super::route_timing::poll_before;
use super::session_pool::{
    AuthenticationAdmission, AuthenticationPriority, DialFailure, HistoricalPacing,
};
use super::*;
use crate::discovery::{Announce, visibility::DiscoveryVisibility};
use crate::eventlog::LogError;
use crate::identity::device::PublicIdentity;
use crate::storage::work_summary::{ProofWriter, ProofWrites};
use crate::transport::{SecureChannel, TransportError, VerifiedPeer};
use std::{
    io,
    path::Path,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::net::TcpStream;

/// Captured before operation guards, so even a later error/cancellation retires
/// those guards before publishing an actual policy-generation dependency change.
pub(super) struct ProfilePolicyWake<'a> {
    generation: &'a PrivacyGeneration,
    before: u64,
    wake: crate::storage::database::MaintenanceWake,
}
impl Drop for ProfilePolicyWake<'_> {
    fn drop(&mut self) {
        if self.generation.load(Ordering::Acquire) != self.before {
            self.wake.notify();
        }
    }
}

struct ProfileFactWake {
    changed: bool,
    writer: ProofWriter,
    proofs: ProofWrites,
    wake: Option<crate::storage::database::MaintenanceWake>,
}
impl ProfileFactWake {
    fn record(&mut self, directory: &mut PeerDirectory, proof: &Announce) -> io::Result<()> {
        use super::privacy_routes::RouteChange;
        let before = directory.revision();
        directory.record(proof)?;
        if directory.revision() != before {
            self.changed = true;
            // Under the same writer guard only this commit can have advanced
            // the journal. A role or binding transition deliberately leaves a gap.
            match directory
                .changes()
                .changes_since(before)
                .and_then(|mut changes| changes.next().map(|(_, kind)| *kind))
            {
                Some(RouteChange::Display) => self.proofs.display += 1,
                Some(RouteChange::Port) => self.proofs.port += 1,
                Some(RouteChange::NewRoute) | None => self.proofs.other += 1,
            }
        }
        Ok(())
    }
}
impl Drop for ProfileFactWake {
    fn drop(&mut self) {
        if self.changed
            && let Some(wake) = &self.wake
        {
            wake.notify();
        }
        self.proofs.observe(self.writer);
    }
}

/// A valid signed account change for an otherwise unchanged, previously pinned device.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AccountBindingChange {
    pub device_id: String,
    pub previous_account_id: String,
    pub current_account_id: String,
}

pub(in crate::node) struct PrivacyState {
    pub policy: PrivacyPolicy,
    pub proofs: PeerDirectory,
    pub own: Announce,
    pub visibility: Arc<DiscoveryVisibility>,
    pub routes: super::privacy_routes::RouteCache,
}
#[derive(Clone, PartialEq, Eq)]
pub(in crate::node) struct ManifestScope {
    pub parent: crate::eventlog::ConversationId,
    pub author: crate::eventlog::Author,
    pub event: crate::eventlog::EventId,
}
/// Local encrypted metadata only: never included in message history or wire frames.
#[derive(serde::Serialize, serde::Deserialize)]
pub(in crate::node) struct StoredManifestScope {
    pub(in crate::node) file: crate::eventlog::ConversationId,
    pub(in crate::node) parent: crate::eventlog::ConversationId,
    pub(in crate::node) author: crate::eventlog::Author,
    pub(in crate::node) event: crate::eventlog::EventId,
}
/// Keep the atomic revision as the admission fence. The sole account-access
/// worker also needs a coalesced wake, including changes during its exchange.
/// No writer can advance the revision without notifying that worker.
#[derive(Default)]
pub(super) struct PrivacyGeneration {
    value: AtomicU64,
    access_changed: tokio::sync::Notify,
}

impl PrivacyGeneration {
    pub(super) fn load(&self, order: Ordering) -> u64 {
        self.value.load(order)
    }

    pub(super) fn fetch_add(&self, amount: u64, order: Ordering) -> u64 {
        let previous = self.value.fetch_add(amount, order);
        self.access_changed.notify_one();
        previous
    }

    pub(super) async fn access_changed(&self) {
        self.access_changed.notified().await;
    }
}

pub(in crate::node) struct PrivacyControl {
    pub state: RwLock<Option<PrivacyState>>,
    pub gate: Arc<tokio::sync::RwLock<()>>,
    pub generation: PrivacyGeneration,
    pub projection_revision: AtomicU64,
    pub route_probe_cursor: AtomicU64,
    pub route_probe_work: Arc<tokio::sync::Notify>,
    pub route_probe_retries: Mutex<super::privacy_routing::PrivateProbeRetries>,
    // Last: legacy privacy files and admission captures drop before storage.
    _storage: Option<Arc<crate::storage::profile::context::ProfileStorage>>,
}
impl Default for PrivacyControl {
    fn default() -> Self {
        Self {
            state: RwLock::default(),
            gate: Arc::default(),
            generation: PrivacyGeneration::default(),
            projection_revision: AtomicU64::default(),
            route_probe_cursor: AtomicU64::default(),
            route_probe_work: Arc::default(),
            route_probe_retries: Mutex::new(super::privacy_routing::private_probe_retries()),
            _storage: None,
        }
    }
}
impl PrivacyControl {
    pub(in crate::node) fn with_storage(
        storage: Arc<crate::storage::profile::context::ProfileStorage>,
    ) -> Self {
        Self {
            _storage: Some(storage),
            ..Self::default()
        }
    }
}
fn denied() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "privacy operation denied")
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum DialPurpose<'a> {
    DirectFile { account: &'a str, network: u64 },
    Ordinary,
    ScheduledProbe,
    ForcedProbe,
    Interactive,
    MailboxWatch,
    Forum { serving: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectBudget {
    Adaptive,
    HistoricalProbe,
    SlowRetry,
}

impl DialPurpose<'_> {
    fn pacing(
        self,
        priority: AuthenticationPriority,
        admission: AuthenticationAdmission,
    ) -> HistoricalPacing {
        if matches!(self, Self::Ordinary | Self::ScheduledProbe)
            && priority == AuthenticationPriority::Ordinary
            && matches!(admission, AuthenticationAdmission::Backpressure)
        {
            HistoricalPacing::Speculative
        } else {
            HistoricalPacing::Standard
        }
    }

    fn connect_budget(
        self,
        historical: bool,
        pacing: HistoricalPacing,
        short_retry: impl FnOnce() -> bool,
    ) -> ConnectBudget {
        if historical && self == Self::ScheduledProbe {
            ConnectBudget::HistoricalProbe
        } else if !historical
            && pacing == HistoricalPacing::Speculative
            && matches!(self, Self::Ordinary | Self::ScheduledProbe)
            && short_retry()
        {
            ConnectBudget::SlowRetry
        } else {
            ConnectBudget::Adaptive
        }
    }
}

const SLOW_AUTHENTICATION: Duration = Duration::from_secs(2);

fn should_pause_slow_route(
    error: &TransportError,
    elapsed: Duration,
    tcp_ready: Option<Duration>,
    historical: bool,
    pacing: HistoricalPacing,
) -> bool {
    if elapsed < SLOW_AUTHENTICATION || historical || pacing != HistoricalPacing::Speculative {
        return false;
    }
    match error {
        TransportError::Io(error) => match error.kind() {
            io::ErrorKind::ConnectionRefused
            | io::ErrorKind::TimedOut
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::UnexpectedEof => true,
            // Only a failed TCP connect can qualify a route as unreachable.
            io::ErrorKind::HostUnreachable | io::ErrorKind::NetworkUnreachable => {
                tcp_ready.is_none()
            }
            _ => false,
        },
        _ => super::session_pool::remote_dial_timed_out(error),
    }
}

impl ConnectBudget {
    async fn connect<T>(
        self,
        connect: impl std::future::Future<Output = io::Result<T>>,
    ) -> io::Result<T> {
        // Only TCP establishment spends this budget. Queue and handshake
        // ownership remain with the outer dial.
        let limit = match self {
            Self::Adaptive => return connect.await,
            Self::HistoricalProbe => super::transport::HANDSHAKE_TIMEOUT * 4 / 5,
            Self::SlowRetry => Duration::from_secs(4),
        };
        let until = tokio::time::Instant::now() + limit;
        poll_before(until, std::pin::pin!(connect))
            .await
            .ok_or_else(|| {
                use crate::storage::work_summary::{Activity, activity};
                activity(if self == Self::HistoricalProbe {
                    Activity::HistoricalConnectExpired
                } else {
                    Activity::SlowRetryExpired
                });
                io::Error::from(io::ErrorKind::TimedOut)
            })?
    }
}

impl Node {
    pub(super) fn profile_policy_wake(&self) -> ProfilePolicyWake<'_> {
        ProfilePolicyWake {
            generation: &self.privacy.generation,
            before: self.privacy.generation.load(Ordering::Acquire),
            wake: self.storage.database().maintenance_waker(),
        }
    }

    /// Restrict public discovery to enumerated physical LAN interfaces. Known,
    /// explicitly authorized contacts can still use existing TCP routes.
    pub fn physical_lan_only(&self) -> bool {
        self.physical_lan_only.load(Ordering::Acquire)
    }

    /// Startup-only policy. Call before configure_privacy and network launch.
    pub fn initialize_physical_lan_only(&self, enabled: bool) {
        self.physical_lan_only.store(enabled, Ordering::Release);
    }

    pub async fn set_physical_lan_only(&self, enabled: bool) {
        self.set_physical_lan_only_if(enabled, |commit| commit())
            .await
            .unwrap();
    }

    /// Revalidate host authority after waiting for active discovery sends.
    pub async fn set_physical_lan_only_if(
        &self,
        enabled: bool,
        mut authorize: impl FnMut(&mut dyn FnMut() -> io::Result<()>) -> io::Result<()>,
    ) -> io::Result<()> {
        let _profile_wake = self.profile_policy_wake();
        let _policy_guard = self.privacy.gate.write().await;
        let visibility = self
            .privacy
            .state
            .read()
            .expect("privacy state lock not poisoned")
            .as_ref()
            .map(|state| Arc::clone(&state.visibility));
        let mut commit_node = || {
            if self.physical_lan_only() == enabled {
                return Ok(());
            }
            self.physical_lan_only.store(enabled, Ordering::Release);
            self.privacy.generation.fetch_add(1, Ordering::SeqCst);
            self.sessions.clear();
            self.clear_bridge_introductions();
            self.public_mail_policy_changed();
            self.bridge_notify.notify_one();
            Ok(())
        };
        if let Some(visibility) = visibility {
            visibility
                .set_physical_lan_only_if(enabled, |commit_visibility| {
                    authorize(&mut || {
                        commit_visibility()?;
                        commit_node()
                    })
                })
                .await
        } else {
            authorize(&mut commit_node)
        }
    }

    /// Configure before starting any network tasks. Unconfigured SDK constructors
    /// keep their legacy public behavior. Corrupt durable policy/proofs return errors.
    pub fn configure_privacy(
        &self,
        directory: &Path,
        password: &str,
        own: &Announce,
        visibility: Arc<DiscoveryVisibility>,
    ) -> io::Result<()> {
        if !own.valid_presence()
            || own.public() != self.identity.public()
            || own.account_id() != Some(self.account_id())
        {
            return Err(denied());
        }
        self.open_privacy(directory, password, Some(own), visibility)
    }

    /// Restore the encrypted contact and routing state for local admission.
    /// Never invent a listener or advertise a historical address. The host
    /// must refresh its own signed endpoint before launching a participant.
    pub fn restore_offline_privacy(
        &self,
        directory: &Path,
        password: &str,
        visibility: Arc<DiscoveryVisibility>,
    ) -> io::Result<()> {
        for store in ["privacy.policy", "peer-proofs", "peer-routes"] {
            if !directory.join(store).try_exists()? {
                return Err(io::ErrorKind::NotFound.into());
            }
        }
        self.open_privacy(directory, password, None, visibility)
    }

    fn open_privacy(
        &self,
        directory: &Path,
        password: &str,
        announced: Option<&Announce>,
        visibility: Arc<DiscoveryVisibility>,
    ) -> io::Result<()> {
        let policy_path = directory.join("privacy.policy");
        let proof_path = directory.join("peer-proofs");
        let route_path = directory.join("peer-routes");
        let open_proofs = || PeerDirectory::open(&proof_path, password);
        let open_routes = || super::privacy_routes::RouteCache::open(&route_path, password);
        // Reopening existing files does independent, read-only work. Keep
        // first-start creation and recovery of missing files ordered.
        let (policy, proofs, routes) = if proof_path.is_file() && route_path.is_file() {
            std::thread::scope(|scope| {
                let proofs = scope.spawn(open_proofs);
                let routes = scope.spawn(open_routes);
                let policy = PrivacyPolicy::open(&policy_path, password);
                (
                    policy,
                    Some(
                        proofs
                            .join()
                            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                    ),
                    Some(
                        routes
                            .join()
                            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                    ),
                )
            })
        } else {
            (PrivacyPolicy::open(&policy_path, password), None, None)
        };
        let policy = policy?;
        visibility.initialize_public(!policy.invisible())?;
        visibility.initialize_physical_lan_only(self.physical_lan_only())?;
        let mut proofs = proofs.unwrap_or_else(open_proofs)?;
        let own = if let Some(current) = announced {
            proofs.record_own(current, &self.identity.public())?;
            current.clone()
        } else {
            proofs
                .by_id(&self.user_id())
                .filter(|current| {
                    current.public() == self.identity.public()
                        && current.account_id() == Some(self.account_id())
                        && current.valid_presence()
                })
                .cloned()
                .ok_or_else(denied)?
        };
        for device in self.linked_devices() {
            proofs.authorize_linked_device(device.clone(), &self.account_id())?;
            self.roster
                .lock()
                .expect("roster lock not poisoned")
                .authorize_linked_account(&device.public, &device.certificate);
        }
        let mut routes = routes.unwrap_or_else(open_routes)?;
        let has_routes = !routes.is_empty();
        routes.observe_first_route(self.privacy.route_probe_work.clone());
        let next = PrivacyState {
            policy,
            proofs,
            own,
            visibility,
            routes,
        };
        let mut state = self.privacy.state.write().map_err(|_| denied())?;
        if state.is_some() {
            return Err(denied());
        }
        *state = Some(next);
        drop(state);
        if has_routes {
            self.privacy.route_probe_work.notify_one();
        }
        Ok(())
    }
    /// Return current local policy; unconfigured SDK nodes report the public default.
    pub fn privacy_snapshot(&self) -> PrivacySnapshot {
        self.privacy
            .state
            .read()
            .expect("privacy lock not poisoned")
            .as_ref()
            .map(|s| s.policy.snapshot())
            .unwrap_or(PrivacySnapshot {
                version: 2,
                invisible: false,
                allowed_accounts: Vec::new(),
                contacts_only: false,
                blocked_accounts: Vec::new(),
            })
    }
    /// Persist visibility and synchronize disclosure boundaries on a configured node.
    pub async fn set_invisible(&self, invisible: bool) -> io::Result<()> {
        self.set_invisible_if(invisible, || Ok(())).await
    }
    /// Recheck authorization after acquiring the policy gate, before durable mutation.
    /// Enabling invisibility first drains public announcements; failures restore visibility.
    pub async fn set_invisible_if(
        &self,
        invisible: bool,
        authorize: impl FnOnce() -> io::Result<()> + Send,
    ) -> io::Result<()> {
        self.set_invisible_guarded(invisible, |commit| {
            authorize()?;
            commit()
        })
        .await
    }

    /// Await network/policy serialization, then let host authority enclose the
    /// synchronous policy commit and invalidation. No state lock is held when
    /// authority is acquired, and no host guard crosses a network await.
    /// The callback must execute the supplied commit exactly once while its
    /// authority is held and propagate the commit result; reject without calling
    /// the commit when authority is absent.
    pub async fn set_invisible_guarded(
        &self,
        invisible: bool,
        authorize: impl FnOnce(&mut dyn FnMut() -> io::Result<()>) -> io::Result<()> + Send,
    ) -> io::Result<()> {
        let _profile_wake = self.profile_policy_wake();
        let _operation = self.privacy.gate.write().await;
        let (visibility, previous) = {
            let state = self.privacy.state.read().map_err(|_| denied())?;
            let state = state.as_ref().ok_or_else(denied)?;
            (state.visibility.clone(), state.policy.invisible())
        };
        if previous == invisible {
            return authorize(&mut || Ok(()));
        }
        if invisible {
            visibility.set_public(false).await;
        }
        let result = authorize(&mut || {
            self.privacy
                .state
                .write()
                .map_err(|_| denied())?
                .as_mut()
                .ok_or_else(denied)?
                .policy
                .set_invisible(invisible)?;
            self.privacy.generation.fetch_add(1, Ordering::SeqCst);
            if invisible {
                self.clear_bridge_introductions();
            }
            Ok(())
        });
        if let Err(error) = result {
            if invisible {
                visibility.set_public(!previous).await;
            }
            return Err(error);
        }
        if !invisible {
            visibility.set_public(true).await;
            self.public_mail_policy_changed();
            self.bridge_notify.notify_one();
        }
        Ok(())
    }
    /// Persist a manual grant/revocation; a grant also publishes private return presence.
    pub async fn set_allowed(&self, account: &str, allowed: bool) -> io::Result<()> {
        self.set_allowed_if(account, allowed, || Ok(())).await
    }
    /// Invoke authorization under the serialized policy gate before changing permission.
    /// Revocation invalidates prior channels without deleting local history.
    pub async fn set_allowed_if(
        &self,
        account: &str,
        allowed: bool,
        authorize: impl FnOnce() -> io::Result<()> + Send,
    ) -> io::Result<()> {
        self.set_allowed_guarded(account, allowed, |commit| {
            authorize()?;
            commit()
        })
        .await
    }

    /// Enclose the complete durable grant/revocation after acquiring the policy
    /// gate. Grant validation precedes authority, matching the legacy `_if` API.
    /// The callback follows the commit contract of [`Self::set_invisible_guarded`].
    pub async fn set_allowed_guarded(
        &self,
        account: &str,
        allowed: bool,
        authorize: impl FnOnce(&mut dyn FnMut() -> io::Result<()>) -> io::Result<()> + Send,
    ) -> io::Result<()> {
        let _profile_wake = self.profile_policy_wake();
        {
            let _operation = self.privacy.gate.write().await;
            self.change_allowed_locked_guarded(
                account,
                allowed,
                PermissionSource::Manual,
                authorize,
            )?;
        }
        if allowed {
            self.publish_presence(account).await;
        }
        Ok(())
    }
    /// Update personal admission under the same gate as receive operations.
    pub async fn set_personal_privacy_guarded(
        &self,
        account: Option<&str>,
        enabled: bool,
        authorize: impl FnOnce(&mut dyn FnMut() -> io::Result<()>) -> io::Result<()> + Send,
    ) -> io::Result<()> {
        let _wake = self.profile_policy_wake();
        let _operation = self.privacy.gate.write().await;
        authorize(&mut || {
            if account == Some(self.account_id().as_str()) {
                return Err(denied());
            }
            let mut guard = self
                .privacy
                .state
                .write()
                .expect("privacy lock not poisoned");
            let state = guard.as_mut().ok_or_else(denied)?;
            let changed = match account {
                Some(account) => state.policy.set_blocked(account, enabled)?,
                None => state.policy.set_contacts_only(enabled)?,
            };
            if changed {
                self.privacy.generation.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        })
    }

    pub(super) fn personal_contacts_only(&self) -> bool {
        self.privacy
            .state
            .read()
            .expect("privacy lock not poisoned")
            .as_ref()
            .is_some_and(|state| state.policy.contacts_only())
    }

    pub(super) fn personal_peer_allowed(
        &self,
        public: &PublicIdentity,
        announcement: Option<&Announce>,
    ) -> bool {
        let guard = self
            .privacy
            .state
            .read()
            .expect("privacy lock not poisoned");
        let Some(state) = guard
            .as_ref()
            .filter(|state| state.policy.has_personal_restrictions())
        else {
            return true;
        };
        let account = state.proofs.account_for(public).or_else(|| {
            announcement
                .filter(|proof| proof.public() == *public && proof.verify())
                .and_then(Announce::account_id)
        });
        account.as_deref() == Some(self.account_id().as_str())
            || state.policy.allows_personal(account.as_deref())
    }

    /// Inspect current signed claims without persisting discovery or granting trust.
    pub fn account_binding_changes(&self, account: &str) -> Vec<AccountBindingChange> {
        let guard = self
            .privacy
            .state
            .read()
            .expect("privacy state lock not poisoned");
        let Some(state) = guard.as_ref() else {
            return Vec::new();
        };
        let roster = self.roster.lock().expect("roster lock not poisoned");
        let mut changes: Vec<_> = roster
            .announcements()
            .iter()
            .filter_map(|proof| state.proofs.account_binding_change(proof))
            .filter(|change| {
                change.previous_account_id == account || change.current_account_id == account
            })
            .collect();
        changes.sort_by(|a, b| a.device_id.cmp(&b.device_id));
        changes
    }

    /// Explicitly accept only the reviewed device and account pair. The existing
    /// manual permission owner performs the grant; verification/history stay separate.
    pub async fn accept_account_binding_change_guarded(
        &self,
        expected: &AccountBindingChange,
        authorize: impl FnOnce(&mut dyn FnMut() -> io::Result<()>) -> io::Result<()> + Send,
    ) -> io::Result<()> {
        let _profile_wake = self.profile_policy_wake();
        {
            let _operation = self.privacy.gate.write().await;
            self.change_allowed_locked_guarded_selected(
                &expected.current_account_id,
                true,
                PermissionSource::Manual,
                authorize,
                Some(expected),
            )?;
        }
        self.publish_presence(&expected.current_account_id).await;
        Ok(())
    }

    /// Explicitly grant reply permission durably before publishing private presence.
    /// Background operations must not call this user-intent boundary.
    pub async fn initiate_contact(&self, account: &str) -> io::Result<()> {
        self.initiate_contact_if(account, || Ok(())).await
    }
    /// The enqueue acceptance path commits permission locally; its outbox owns
    /// transport scheduling, including publication of signed return presence.
    #[cfg(test)]
    pub(in crate::node) async fn initiate_contact_locally(&self, account: &str) -> io::Result<()> {
        self.change_allowed(account, true, PermissionSource::Initiated, || Ok(()))
            .await
    }
    /// Await policy serialization without holding the host session. Then enclose
    /// the complete synchronous local grant in the owner's operation guard.
    pub async fn initiate_contact_locally_if(
        &self,
        account: &str,
        authorize: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let _profile_wake = self.profile_policy_wake();
        // Reusing a durable grant is an observation, not a policy transition.
        // Handshakes hold the disclosure gate while doing network IO; taking
        // its writer for every message makes local acceptance depend on them.
        if self.local_contact_grant_current(account) {
            let mut current = false;
            authorize(&mut || {
                current = self.local_contact_grant_current(account);
                Ok(())
            })?;
            if current {
                return Ok(());
            }
        }
        let _operation = self.privacy.gate.write().await;
        authorize(&mut || {
            self.change_allowed_locked(account, true, PermissionSource::Initiated, || Ok(()))
                .map_err(|error| NodeError::Log(crate::eventlog::LogError::Io(error)))
        })
    }

    pub(super) fn local_contact_grant_current(&self, account: &str) -> bool {
        let announcements = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .announcements();
        let state = self
            .privacy
            .state
            .read()
            .expect("privacy lock not poisoned");
        state.as_ref().is_none_or(|state| {
            state.policy.allows(account)
                && announcements
                    .iter()
                    .filter(|proof| proof.account_id().as_deref() == Some(account))
                    .all(|proof| {
                        state.proofs.account_for(&proof.public()).as_deref() == Some(account)
                            && state.proofs.accepts_binding(proof)
                    })
        })
    }
    /// Recheck the active owner under the policy gate before committing an initiated grant.
    /// A prior manual grant is retained rather than demoted to initiated permission.
    pub async fn initiate_contact_if(
        &self,
        account: &str,
        authorize: impl FnOnce() -> io::Result<()> + Send,
    ) -> io::Result<()> {
        self.initiate_contact_guarded(account, |commit| {
            authorize()?;
            commit()
        })
        .await
    }

    /// Enclose an initiated grant before best-effort private presence publication.
    /// The callback follows the commit contract of [`Self::set_invisible_guarded`].
    pub async fn initiate_contact_guarded(
        &self,
        account: &str,
        authorize: impl FnOnce(&mut dyn FnMut() -> io::Result<()>) -> io::Result<()> + Send,
    ) -> io::Result<()> {
        let _profile_wake = self.profile_policy_wake();
        {
            let _operation = self.privacy.gate.write().await;
            self.change_allowed_locked_guarded(
                account,
                true,
                PermissionSource::Initiated,
                authorize,
            )?;
        }
        self.publish_presence(account).await;
        Ok(())
    }
    #[cfg(test)]
    async fn change_allowed(
        &self,
        account: &str,
        allowed: bool,
        source: PermissionSource,
        authorize: impl FnOnce() -> io::Result<()> + Send,
    ) -> io::Result<()> {
        let _profile_wake = self.profile_policy_wake();
        let _operation = self.privacy.gate.write().await;
        self.change_allowed_locked(account, allowed, source, authorize)
    }
    /// Caller holds the privacy gate. Keep the legacy authorization/validation
    /// ordering; owner enqueue wraps this entire body before taking state locks.
    fn change_allowed_locked(
        &self,
        account: &str,
        allowed: bool,
        source: PermissionSource,
        authorize: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        self.change_allowed_locked_guarded(account, allowed, source, |commit| {
            authorize()?;
            commit()
        })
    }

    /// Caller holds the policy gate. Validate with a short state read, release
    /// it before host authorization, then acquire writes inside the commit.
    /// This retains session -> privacy-state lock order used by local enqueue.
    fn change_allowed_locked_guarded(
        &self,
        account: &str,
        allowed: bool,
        source: PermissionSource,
        authorize: impl FnOnce(&mut dyn FnMut() -> io::Result<()>) -> io::Result<()>,
    ) -> io::Result<()> {
        self.change_allowed_locked_guarded_selected(account, allowed, source, authorize, None)
    }

    fn change_allowed_locked_guarded_selected(
        &self,
        account: &str,
        allowed: bool,
        source: PermissionSource,
        authorize: impl FnOnce(&mut dyn FnMut() -> io::Result<()>) -> io::Result<()>,
        expected: Option<&AccountBindingChange>,
    ) -> io::Result<()> {
        let announcements = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .announcements();
        let endpoints = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .peers();
        let matches: Vec<_> = announcements
            .into_iter()
            .filter(|a| {
                a.account_id().as_deref() == Some(account)
                    && a.verify()
                    && expected.is_none_or(|change| change.device_id == a.user_id)
            })
            .collect();
        let prepared = {
            let guard = self.privacy.state.read().map_err(|_| denied())?;
            guard
                .as_ref()
                .map(|state| {
                    if let Some(expected) = expected {
                        let proposal = matches
                            .first()
                            .and_then(|proof| state.proofs.account_binding_change(proof));
                        if matches.len() != 1 || proposal.as_ref() != Some(expected) {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "account change is no longer current",
                            ));
                        }
                    }
                    let before = state.policy.snapshot();
                    let name = if allowed {
                        let cached = state
                            .proofs
                            .announcements()
                            .into_iter()
                            .find(|a| a.account_id().as_deref() == Some(account));
                        Some(
                            matches
                                .first()
                                .or(cached.as_ref())
                                .map(|a| a.name.clone())
                                .or_else(|| {
                                    before
                                        .allowed_accounts
                                        .iter()
                                        .find(|a| a.id == account)
                                        .map(|a| a.name.clone())
                                })
                                .ok_or_else(denied)?,
                        )
                    } else {
                        None
                    };
                    Ok::<_, io::Error>((before, name))
                })
                .transpose()?
        };
        let Some((before, name)) = prepared else {
            return authorize(&mut || Ok(()));
        };
        authorize(&mut || {
            let mut guard = self.privacy.state.write().map_err(|_| denied())?;
            let state = guard.as_mut().ok_or_else(denied)?;
            let reviewed_roster = expected
                .map(|_| self.roster.lock().map_err(|_| denied()))
                .transpose()?;
            if let Some(expected) = expected {
                let current = reviewed_roster
                    .as_ref()
                    .expect("reviewed roster")
                    .announcements()
                    .into_iter()
                    .find(|proof| proof.user_id == expected.device_id)
                    .and_then(|proof| state.proofs.account_binding_change(&proof));
                if current.as_ref() != Some(expected) || matches.len() != 1 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "account change is no longer current",
                    ));
                }
            }
            if let Some(name) = name.as_ref() {
                for proof in &matches {
                    let binding_changed =
                        state.proofs.account_for(&proof.public()) != proof.account_id();
                    state.proofs.record_explicit_account(proof)?;
                    if binding_changed {
                        // Invalidate even when a later policy save fails.
                        self.privacy.generation.fetch_add(1, Ordering::SeqCst);
                    }
                    if let Some(endpoint) = endpoints.iter().find(|p| p.public == proof.public()) {
                        state.routes.record(&endpoint.public, endpoint.addr.ip())?;
                    }
                }
                state.policy.grant(account, name, source.clone())?;
            } else {
                state.policy.revoke(account)?;
            }
            if before != state.policy.snapshot() {
                self.privacy.generation.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        })
    }
    async fn publish_presence(&self, account: &str) {
        if self
            .privacy
            .state
            .read()
            .expect("privacy lock not poisoned")
            .is_none()
        {
            return;
        }
        let targets = self.routing_peers();
        // Bound the whole best-effort publication, not N times the handshake
        // deadline. Cancellation drops the current dial and its operation guard;
        // no detached tasks outlive the runtime or undo the committed grant.
        let _ = tokio::time::timeout(super::transport::HANDSHAKE_TIMEOUT, async {
            for target in targets
                .into_iter()
                .filter(|p| p.account_id.as_deref() == Some(account))
            {
                // Authentication alone conveys our signed listening presence.
                let _ = self.privacy_dial(target.addr, &target.public).await;
            }
        })
        .await;
    }
    pub(in crate::node) async fn initiate_device_locally_if(
        &self,
        public: &PublicIdentity,
        authorize: &mut (
                 impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send
             ),
    ) -> Result<(), NodeError> {
        self.initiate_device_authorized(public, false, authorize)
            .await
    }

    pub(in crate::node) async fn initiate_device_if(
        &self,
        public: &PublicIdentity,
        authorize: &mut (
                 impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send
             ),
    ) -> Result<(), NodeError> {
        self.initiate_device_authorized(public, true, authorize)
            .await
    }

    async fn initiate_device_authorized(
        &self,
        public: &PublicIdentity,
        publish: bool,
        authorize: &mut (
                 impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send
             ),
    ) -> Result<(), NodeError> {
        let discovered_account = {
            self.roster
                .lock()
                .expect("roster lock")
                .announcement(public)
                .and_then(Announce::account_id)
        };
        let account = discovered_account.or_else(|| {
            self.privacy
                .state
                .read()
                .ok()?
                .as_ref()?
                .proofs
                .account_for(public)
        });
        if let Some(account) = account {
            self.initiate_contact_locally_if(&account, authorize)
                .await?;
            if publish {
                self.publish_presence(&account).await;
            }
            Ok(())
        } else {
            authorize(&mut || {
                if self.privacy_snapshot().invisible {
                    Err(NodeError::Authorization(
                        "private device has no verified account".into(),
                    ))
                } else {
                    Ok(())
                }
            })
        }
    }

    pub(in crate::node) fn account_allowed(
        &self,
        public: &PublicIdentity,
        announcement: Option<&Announce>,
    ) -> bool {
        let state = self
            .privacy
            .state
            .read()
            .expect("privacy lock not poisoned");
        let Some(state) = state.as_ref() else {
            return true;
        };
        if !state.policy.invisible() {
            return true;
        }
        let account = state.proofs.account_for(public).or_else(|| {
            announcement
                .filter(|a| a.public() == *public && a.verify())
                .and_then(Announce::account_id)
        });
        account.is_some_and(|a| a == self.account_id() || state.policy.allows(&a))
    }
    pub(in crate::node) fn group_member(&self, public: &PublicIdentity) -> Result<bool, LogError> {
        self.visit_shared_group_members(MembershipQuery::<()>::Device(public))
    }

    /// Visit each current local membership once, stopping when the caller has
    /// resolved every requested peer. A partial scan cannot prove absence.
    pub(in crate::node) fn visit_shared_group_members<V: Copy>(
        &self,
        mut targets: MembershipQuery<'_, V>,
    ) -> Result<bool, LogError> {
        let channel_ids = {
            let book = self.channels.lock().expect("channels lock not poisoned");
            book.channel_ids()
        };
        // One shared allowance advances stale signed authority without replaying
        // historical message bodies or granting from the live display cache.
        let mut budget = crate::eventlog::sync::network::PreparationBudget::default();
        let mut pending = false;
        let me = self.identity.public();
        let mut query = |ids: &[crate::eventlog::ConversationId]| {
            let log = self.log.lock().expect("log lock not poisoned");
            self.channel_checkpoints.visit_membership_page(
                log.repository()?,
                ids,
                &me,
                &mut targets,
            )
        };
        let mut remaining = channel_ids.as_slice();
        while !remaining.is_empty() {
            let index = match query(remaining)? {
                MembershipPage::Resolved => return Ok(true),
                MembershipPage::Checked(count) => {
                    remaining = &remaining[count..];
                    continue;
                }
                MembershipPage::Prepare(index) => index,
            };
            // The page ends at the first stale source. Never replay already
            // checked groups or let this repair reset the shared allowance.
            let id = remaining[index];
            remaining = &remaining[index + 1..];
            match self.prepare_channel_admission(id, &mut budget) {
                Ok(()) => match query(std::slice::from_ref(&id))? {
                    MembershipPage::Resolved => return Ok(true),
                    MembershipPage::Checked(_) => {}
                    MembershipPage::Prepare(_) => pending = true,
                },
                Err(LogError::StaleCursor) => pending = true,
                Err(error) => return Err(error),
            }
        }
        if pending {
            Err(LogError::StaleCursor)
        } else {
            Ok(false)
        }
    }

    pub(in crate::node) fn group_departure_peer(&self, public: &PublicIdentity) -> bool {
        let book = self.channels.lock().expect("channels lock not poisoned");
        book.departure_link(&self.user_id(), &public.user_id())
    }
    pub(in crate::node) fn known_account_allowed(&self, public: &PublicIdentity) -> bool {
        if self
            .privacy
            .state
            .read()
            .expect("privacy lock not poisoned")
            .as_ref()
            .is_none_or(|state| !state.policy.invisible())
        {
            return true;
        }
        let announce = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .announcement(public)
            .cloned();
        self.account_allowed(public, announce.as_ref())
    }
    pub(in crate::node) fn manifest_scopes(
        &self,
        file: crate::eventlog::ConversationId,
    ) -> impl Iterator<Item = Result<ManifestScope, LogError>> + use<> {
        let mut offers = self
            .files
            .lock()
            .expect("files lock")
            .offers(Some(file), None)
            .map(|offer| {
                offer.map(|offer| ManifestScope {
                    parent: offer.parent,
                    author: offer.author,
                    event: offer.event,
                })
            });
        #[cfg(test)]
        let withheld = self.withheld_file_scopes.lock().unwrap().contains(&file);
        #[cfg(not(test))]
        let withheld = false;
        let mut sent = self.manifest_scopes.scopes(file);
        let mut check_sent = false;
        std::iter::from_fn(move || {
            if let Some(scope) = offers.next() {
                // A read error cannot prove absence. Preserve the fallible
                // traversal for any caller that continues past the error.
                check_sent = true;
                return Some(scope);
            }
            // Even legacy sent scopes require an offer by this device in
            // the same account and file. An empty all-author page rules
            // them out for this traversal only.
            if check_sent { sent.next() } else { None }
        })
        .filter(move |_| !withheld)
    }
    pub(in crate::node) fn has_file_scope(
        &self,
        file: crate::eventlog::ConversationId,
    ) -> Result<bool, LogError> {
        self.file_scope_book(file)
            .map_or(Ok(false), |book| book.has_offer(file))
    }

    pub(in crate::node) fn file_scope_book(
        &self,
        _file: crate::eventlog::ConversationId,
    ) -> Option<super::filebook::indexed::IndexedFileBook> {
        #[cfg(test)]
        if self.withheld_file_scopes.lock().unwrap().contains(&_file) {
            return None;
        }
        Some(self.files.lock().expect("files lock").clone())
    }
    pub(in crate::node) fn file_scope_revision(&self) -> Result<(u64, u64), LogError> {
        self.manifest_scopes
            .revisions_with_offers(&self.files.lock().expect("files lock"))
    }
    // Incoming scopes are installed with their validated FILES row. This hint
    // invalidates existing network projections without retaining another copy.
    pub(in crate::node) fn remember_manifest_scope(
        &self,
        _file: crate::eventlog::ConversationId,
        _parent: crate::eventlog::ConversationId,
        _author: crate::eventlog::Author,
        _event: crate::eventlog::EventId,
    ) {
        self.privacy
            .projection_revision
            .fetch_add(1, Ordering::SeqCst);
    }
    pub(in crate::node) fn remember_sent_manifest_scope(
        &self,
        file: crate::eventlog::ConversationId,
        parent: crate::eventlog::ConversationId,
        author: crate::eventlog::Author,
        event: crate::eventlog::EventId,
    ) -> Result<(), LogError> {
        // Journal recovery may replay an already committed scope. Invalidate
        // network projections only when the durable scope revision advanced.
        if self.manifest_scopes.insert(
            file,
            ManifestScope {
                parent,
                author,
                event,
            },
        )? {
            self.privacy
                .projection_revision
                .fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }
    /// Replace the stored local proof with this participant's bound endpoint.
    /// The caller is responsible for starting discovery only after this succeeds.
    pub fn update_presence(&self, own: &Announce) -> io::Result<()> {
        if !own.valid_presence()
            || own.public() != self.identity.public()
            || own.account_id() != Some(self.account_id())
        {
            return Err(denied());
        }
        let mut guard = self.privacy.state.write().map_err(|_| denied())?;
        if let Some(state) = guard.as_mut() {
            state.proofs.record_own(own, &self.identity.public())?;
            if state.own != *own {
                state.own = own.clone();
                self.bridge_generation.fetch_add(1, Ordering::AcqRel);
                drop(guard);
                self.sessions.clear_directory();
                self.public_mail_policy_changed();
                self.bridge_notify.notify_one();
            }
        }
        Ok(())
    }
    pub(in crate::node) fn relay_allowed(&self, public: &PublicIdentity) -> bool {
        if !self
            .post_office_enabled
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return false;
        }
        let decide = |announce: Option<&Announce>| {
            let privacy = self
                .privacy
                .state
                .read()
                .expect("privacy lock not poisoned");
            let Some(state) = privacy.as_ref().filter(|s| s.policy.invisible()) else {
                return Some(true);
            };
            let account = state.proofs.account_for(public).or_else(|| {
                announce
                    .filter(|a| a.verify())
                    .and_then(Announce::account_id)
            })?;
            Some(account == self.account_id() || state.policy.manually_allows(&account))
        };
        if let Some(allowed) = decide(None) {
            return allowed;
        }
        // Only an unbound relay in invisible mode needs its signed announcement.
        // Release the roster before checking the current policy and proofs again.
        let announce = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .announcement(public)
            .cloned();
        decide(announce.as_ref()).unwrap_or(false)
    }
    fn admitted(&self, peer: &VerifiedPeer) -> Result<bool, LogError> {
        let binding_conflicts = {
            let guard = self
                .privacy
                .state
                .read()
                .expect("privacy lock not poisoned");
            guard.as_ref().is_some_and(|state| {
                peer.announcement()
                    .is_some_and(|new| !state.proofs.accepts_binding(new))
            })
        };
        if binding_conflicts {
            return self.account_transition_admitted(peer);
        }
        Ok(
            self.account_allowed(peer.public_identity(), peer.announcement())
                || self.group_member(peer.public_identity())?
                || self.group_departure_peer(peer.public_identity()),
        )
    }
    // This bit describes disclosure on this connection. Physical-LAN-only
    // peers stay visible to their actual LAN neighbors while overlay contacts
    // receive private presence. Use the connected endpoint, including IPv6 scope.
    fn publicly_visible_at(&self, endpoint: std::net::SocketAddr) -> bool {
        // Dial and accept hold the disclosure gate. Never copy either account
        // list or hold the state lock while enumerating host interfaces.
        let visibility = {
            let privacy = self
                .privacy
                .state
                .read()
                .expect("privacy lock not poisoned");
            let Some(state) = privacy.as_ref() else {
                return !self.physical_lan_only();
            };
            if state.policy.invisible() {
                return false;
            }
            if !self.physical_lan_only() {
                return true;
            }
            Arc::clone(&state.visibility)
        };
        visibility.accepts_source(endpoint)
    }

    fn own_presence(&self) -> Option<Announce> {
        self.privacy
            .state
            .read()
            .expect("privacy lock not poisoned")
            .as_ref()
            .map(|s| s.own.clone())
    }
    #[cfg(test)]
    pub(in crate::node) fn remember_peer(
        &self,
        public: &PublicIdentity,
        announce: Option<&Announce>,
        ip: std::net::IpAddr,
    ) -> Result<(), TransportError> {
        self.remember_peer_with_visibility(public, announce, ip, true)
    }

    pub(in crate::node) fn remember_peer_with_visibility(
        &self,
        public: &PublicIdentity,
        announce: Option<&Announce>,
        ip: std::net::IpAddr,
        publicly_visible: bool,
    ) -> Result<(), TransportError> {
        let ip = crate::transport::net::canonical_peer_ip(ip);
        let Some(announce) = announce else {
            return Ok(());
        };
        if announce.public() != *public || !announce.verify() {
            return Err(TransportError::IdentityMismatch);
        }
        let direct_route_allowed = |state: &PrivacyState| {
            !state.policy.invisible()
                || announce.account_id().is_some_and(|account| {
                    account == self.account_id() || state.policy.allows(&account)
                })
        };
        let group_allowed = || {
            self.group_member(public)
                .map(|member| member || self.group_departure_peer(public))
                .map_err(|error| TransportError::Io(io::Error::other(error)))
        };
        let needs_group = {
            let guard = self
                .privacy
                .state
                .read()
                .expect("privacy lock not poisoned");
            guard
                .as_ref()
                .is_some_and(|state| !direct_route_allowed(state))
        };
        let mut group_member = if needs_group {
            Some(group_allowed()?)
        } else {
            None
        };
        #[cfg(test)]
        if let Some(hook) = self.remember_peer_hook.lock().unwrap().take() {
            hook();
        }
        // Declared before the policy/roster guards: even a later route-write
        // failure wakes retry work only after those guards have retired.
        let mut proof_wake = ProfileFactWake {
            changed: false,
            writer: ProofWriter::Peer,
            proofs: ProofWrites::default(),
            wake: Some(self.storage.database().maintenance_waker()),
        };
        loop {
            let mut guard = self
                .privacy
                .state
                .write()
                .expect("privacy lock not poisoned");
            let Some(state) = guard.as_mut() else {
                break;
            };
            let direct = direct_route_allowed(state);
            if !direct && group_member.is_none() {
                // Policy may have tightened since the read above. Query current
                // membership without the privacy guard, then recheck the owner.
                drop(guard);
                group_member = Some(group_allowed()?);
                continue;
            }
            if announce.account_id().is_some() {
                proof_wake
                    .record(&mut state.proofs, announce)
                    .map_err(|_| TransportError::AdmissionDenied)?;
            }
            if direct || group_member.unwrap_or(false) {
                let known_route = state.routes.contains(public, ip);
                state
                    .routes
                    .record(public, ip)
                    .map_err(|_| TransportError::AdmissionDenied)?;
                proof_wake.changed |= !known_route;
            }
            break;
        }
        self.observe_sibling_availability(public);
        let mut roster = self.roster.lock().expect("roster lock not poisoned");
        if publicly_visible {
            roster.update_authenticated(announce, ip, &self.user_id());
            roster.mark_authenticated(public, std::net::SocketAddr::new(ip, announce.tcp_port));
        } else {
            roster.forget(public);
        }
        drop(roster);
        Ok(())
    }

    /// Persist a verified discovery snapshot outside the roster lock. Historical
    /// proofs grant no permissions and never restore online presence.
    pub(in crate::node) fn cache_discovered_peers(&self) -> io::Result<()> {
        self.cached_peer_snapshot().map(|_| ())
    }

    fn discovery_snapshot(&self) -> (Vec<Announce>, Vec<crate::discovery::PeerRecord>) {
        let roster = self.roster.lock().expect("roster lock not poisoned");
        (roster.announcements(), roster.peers())
    }

    /// Return the captured peers whose certified identities were durably cached.
    /// Public accountless legacy peers retain verified in-memory compatibility;
    /// they are not persisted. Later arrivals belong to the next query.
    pub fn cached_peer_snapshot(&self) -> io::Result<Vec<crate::discovery::PeerRecord>> {
        Self::persist_discovery_snapshot(&self.privacy, self.discovery_snapshot())
    }

    /// Async hosts persist the captured snapshot on the blocking pool. No roster
    /// guard or Node reference is carried into the filesystem operation. The
    /// privacy facade retains its profile context through actual destruction.
    pub async fn cached_peer_snapshot_async(
        &self,
    ) -> io::Result<Vec<crate::discovery::PeerRecord>> {
        self.persist_captured_peers_async(self.discovery_snapshot())
            .await
    }

    pub(in crate::node) async fn persist_captured_peers_async(
        &self,
        snapshot: (Vec<Announce>, Vec<crate::discovery::PeerRecord>),
    ) -> io::Result<Vec<crate::discovery::PeerRecord>> {
        let privacy = self.privacy.clone();
        let work = self
            .runtime_work
            .admit()
            .ok_or_else(|| io::Error::other("node runtime retired"))?;
        if snapshot.0.is_empty() && snapshot.1.is_empty() {
            return Ok(Vec::new());
        }
        #[cfg(test)]
        let hook = self.peer_snapshot_hook.lock().unwrap().take();
        work.spawn_blocking(move || {
            #[cfg(test)]
            if let Some(hook) = hook {
                hook();
            }
            Self::persist_discovery_snapshot(&privacy, snapshot)
        })
        .await
        .map_err(|_| io::Error::other("peer cache task failed"))?
        .into_inner()
    }

    fn persist_discovery_snapshot(
        privacy: &PrivacyControl,
        (proofs, peers): (Vec<Announce>, Vec<crate::discovery::PeerRecord>),
    ) -> io::Result<Vec<crate::discovery::PeerRecord>> {
        let mut dependency = ProfileFactWake {
            changed: false,
            writer: ProofWriter::Snapshot,
            proofs: ProofWrites::default(),
            wake: privacy
                ._storage
                .as_ref()
                .map(|storage| storage.database().maintenance_waker()),
        };
        let mut guard = privacy.state.write().map_err(|_| denied())?;
        let Some(state) = guard.as_mut() else {
            return Ok(peers);
        };
        // One-operation indexes carry no authority beyond this guarded snapshot.
        // Keep the first exact duplicate, preserving first-route selection without
        // letting another exchange key or account binding shadow the valid row.
        let peer_key = |peer: &crate::discovery::PeerRecord| {
            (
                peer.public.ed25519_pub,
                peer.public.x25519_pub,
                peer.account_id.clone(),
            )
        };
        let mut by_identity = std::collections::HashMap::with_capacity(peers.len());
        for (index, peer) in peers.iter().enumerate() {
            by_identity.entry(peer_key(peer)).or_insert(index);
        }
        let mut successful = std::collections::HashSet::with_capacity(proofs.len());
        for proof in proofs {
            let key = (proof.ed25519_pub, proof.x25519_pub, proof.account_id());
            if proof.account_id().is_none() {
                if !state.policy.invisible()
                    && proof.valid_presence()
                    && state.proofs.by_author(&proof.ed25519_pub).is_none()
                {
                    successful.insert(key);
                }
                continue;
            }
            if let Err(error) = dependency.record(&mut state.proofs, &proof) {
                // Rejected bindings are ineligible peers; failed persistence is
                // an unavailable snapshot, never a successful empty roster.
                if error.kind() != io::ErrorKind::InvalidData {
                    return Err(error);
                }
                log::warn!(
                    "discovered peer proof was not cached: {}",
                    super::peer_directory::rejection_code(&error)
                );
                continue;
            }
            if let Some(peer) = by_identity.get(&key).map(|index| &peers[*index]) {
                let ips = if peer.routes.is_empty() {
                    vec![peer.addr.ip()]
                } else {
                    peer.routes
                        .iter()
                        .filter(|route| {
                            route.source != crate::discovery::roster::RouteSource::PostOffice
                        })
                        .map(|route| route.addr.ip())
                        .collect()
                };
                for ip in ips {
                    let known = state.routes.contains(&peer.public, ip);
                    if state.routes.record(&peer.public, ip).is_err() {
                        return Err(io::Error::other("discovered peer route was not cached"));
                    }
                    dependency.changed |= !known;
                }
            }
            successful.insert(key);
        }
        Ok(peers
            .into_iter()
            .filter(|peer| successful.contains(&peer_key(peer)))
            .collect())
    }
    pub(in crate::node) fn guard_channel(
        &self,
        channel: &mut SecureChannel<TcpStream>,
        generation: u64,
    ) {
        let control = self.privacy.clone();
        channel.set_host_generation(generation);
        channel.enable_small_request_window();
        channel.set_io_admission(
            control.gate.clone(),
            Arc::new(move || control.generation.load(Ordering::SeqCst) == generation),
        );
    }
    /// Directory identity, authentication history and presentation grace
    /// cannot revive a contact. Infrastructure has independent recovery.
    pub(super) fn has_live_presence(
        &self,
        expected: &PublicIdentity,
        now: std::time::Instant,
    ) -> bool {
        self.roster
            .lock()
            .expect("roster lock")
            .get(&expected.user_id())
            .is_some_and(|peer| {
                peer.public == *expected
                    && (peer.post_office || peer.presence_deadline(now).is_some())
            })
    }

    pub(in crate::node) fn privacy_route_candidates(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
        announce: Option<&crate::discovery::Announce>,
    ) -> Vec<std::net::SocketAddr> {
        let peer_id = expected.user_id();
        let mut candidates = Vec::with_capacity(10);
        if let Some(preferred) = self
            .preferred_routes
            .lock()
            .expect("routes lock not poisoned")
            .get(&peer_id)
            .copied()
        {
            candidates.push(preferred);
        }
        let mut current_ports = std::collections::HashMap::new();
        let mut supplied_relay_address = false;
        if let Some(peer) = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .get(&peer_id)
            .filter(|peer| peer.public == *expected)
            .cloned()
        {
            let mut routes = peer.routes;
            supplied_relay_address = routes.iter().any(|route| {
                route.source == crate::discovery::roster::RouteSource::PostOffice
                    && route.addr == addr
            }) && !routes.iter().any(|route| {
                route.source != crate::discovery::roster::RouteSource::PostOffice
                    && route.addr == addr
            });
            routes
                .retain(|route| route.source != crate::discovery::roster::RouteSource::PostOffice);
            current_ports.extend(
                routes
                    .iter()
                    .map(|route| (route.addr.ip(), route.addr.port())),
            );
            routes.sort_by_key(|route| route.last_authenticated);
            candidates.extend(routes.into_iter().rev().map(|route| route.addr));
        }
        if let Ok(state) = self.privacy.state.read()
            && let Some(state) = state.as_ref()
        {
            let port = announce.map_or(addr.port(), |proof| proof.tcp_port);
            candidates.extend(
                state
                    .routes
                    .routes_for(Some(&peer_id))
                    .filter(|(public, _)| public == expected)
                    .map(|(_, ip)| std::net::SocketAddr::new(ip, port)),
            );
        }
        for candidate in &mut candidates {
            candidate.set_ip(crate::transport::net::canonical_peer_ip(candidate.ip()));
        }
        // A fresh signed announce replaces an old listening port on the same IP.
        // A successful dial cached for that IP must not silently resurrect the
        // superseded port; other IP paths remain available for fallback.
        candidates.retain(|candidate| {
            current_ports
                .get(&candidate.ip())
                .is_none_or(|port| *port == candidate.port())
        });
        // A fresh one-off endpoint (for example, a pairing listener) can lead
        // before its signed port reaches the roster. Known supplied routes keep
        // their existing order so they cannot displace an authenticated winner.
        if !supplied_relay_address && !candidates.contains(&addr) {
            candidates.insert(0, addr);
        }
        let mut unique = std::collections::HashSet::new();
        candidates.retain(|candidate| unique.insert(*candidate));
        candidates.truncate(10);
        candidates
    }

    /// Resource classification only: neither cached routes nor this hint grant
    /// identity, admission or public presence. All are checked at their owners.
    pub(in crate::node) fn historical_route_candidate(
        &self,
        address: std::net::SocketAddr,
        expected: &PublicIdentity,
        now: std::time::Instant,
    ) -> bool {
        !self.current_recipient_endpoint(address, expected, now)
            && self
                .privacy
                .state
                .read()
                .expect("privacy lock not poisoned")
                .as_ref()
                .is_some_and(|state| {
                    state.routes.contains(
                        expected,
                        crate::transport::net::canonical_peer_ip(address.ip()),
                    )
                })
    }

    fn current_recipient_endpoint(
        &self,
        address: std::net::SocketAddr,
        expected: &PublicIdentity,
        now: std::time::Instant,
    ) -> bool {
        let key = self.peer_endpoint_key(address, expected);
        if self.sessions.recently_authenticated_route(&key, now) {
            return true;
        }
        self.roster
            .lock()
            .expect("roster lock not poisoned")
            .get(&expected.user_id())
            .is_some_and(|peer| {
                peer.public == *expected
                    && peer.presence_routes(now).any(|(route, _, _)| {
                        !matches!(
                            route.source,
                            crate::discovery::roster::RouteSource::PostOffice
                                | crate::discovery::roster::RouteSource::Gateway
                        ) && route.addr.port() == address.port()
                            && crate::transport::net::canonical_peer_ip(route.addr.ip())
                                == crate::transport::net::canonical_peer_ip(address.ip())
                    })
            })
    }

    pub(in crate::node) async fn privacy_dial(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        self.privacy_dial_priority(
            addr,
            expected,
            super::session_pool::AuthenticationPriority::Ordinary,
        )
        .await
    }

    pub(super) async fn private_probe_dial(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
        forced: bool,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        self.privacy_dial_budgeted(
            addr,
            expected,
            super::session_pool::AuthenticationPriority::Ordinary,
            if forced {
                DialPurpose::ForcedProbe
            } else {
                DialPurpose::ScheduledProbe
            },
            super::session_pool::AuthenticationAdmission::Backpressure,
        )
        .await
    }
    pub(in crate::node) async fn privacy_dial_priority(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
        priority: super::session_pool::AuthenticationPriority,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        self.privacy_dial_budgeted(
            addr,
            expected,
            priority,
            DialPurpose::Ordinary,
            super::session_pool::AuthenticationAdmission::Backpressure,
        )
        .await
    }

    /// Explicit caller policy, independent of queue priority. RouteProgress is
    /// selected by bounded delivery and pairing. General callers keep backpressure.
    pub(in crate::node) async fn privacy_dial_with_admission(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
        admission: super::session_pool::AuthenticationAdmission,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        self.privacy_dial_budgeted(
            addr,
            expected,
            super::session_pool::AuthenticationPriority::Ordinary,
            DialPurpose::Ordinary,
            admission,
        )
        .await
    }

    /// Pairing has no safe automatic replay after sending its one-time proof.
    /// Wait for the existing handshake before opening a socket. This changes
    /// neither queue priority nor the enclosing dial deadline.
    pub(in crate::node) async fn privacy_dial_pairing(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        self.privacy_dial_budgeted(
            addr,
            expected,
            super::session_pool::AuthenticationPriority::Ordinary,
            DialPurpose::Interactive,
            super::session_pool::AuthenticationAdmission::RouteProgress,
        )
        .await
    }

    /// Explicit calls bypass only speculative-route admission.
    /// Privacy, pinned authentication and the shared TCP limit remain mandatory.
    pub(in crate::node) async fn privacy_dial_interactive(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        self.privacy_dial_budgeted(
            addr,
            expected,
            super::session_pool::AuthenticationPriority::Ordinary,
            DialPurpose::Interactive,
            super::session_pool::AuthenticationAdmission::Backpressure,
        )
        .await
    }

    pub(super) async fn privacy_dial_direct_file(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
        account: &str,
        network: u64,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        self.privacy_dial_budgeted(
            addr,
            expected,
            super::session_pool::AuthenticationPriority::Ordinary,
            DialPurpose::DirectFile { account, network },
            super::session_pool::AuthenticationAdmission::Backpressure,
        )
        .await
    }

    /// Dedicated bounded mailbox watch, with the same privacy, identity and
    /// authentication admission as an ordinary outgoing connection.
    pub(in crate::node) async fn privacy_watch_dial(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        self.privacy_dial_budgeted(
            addr,
            expected,
            super::session_pool::AuthenticationPriority::Ordinary,
            DialPurpose::MailboxWatch,
            super::session_pool::AuthenticationAdmission::Backpressure,
        )
        .await
    }

    pub(in crate::node) async fn forum_dial(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
        serving: bool,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        self.privacy_dial_budgeted(
            addr,
            expected,
            super::session_pool::AuthenticationPriority::Ordinary,
            DialPurpose::Forum { serving },
            super::session_pool::AuthenticationAdmission::Backpressure,
        )
        .await
    }

    async fn privacy_dial_budgeted(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
        priority: super::session_pool::AuthenticationPriority,
        purpose: DialPurpose<'_>,
        admission: super::session_pool::AuthenticationAdmission,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        // One caller owns every route attempt and the disclosure lease. Keep
        // that lease across Noise identity disclosure, but never accumulate a
        // fresh full deadline for each capacity wait or candidate wave.
        let deadline =
            tokio::time::Instant::now() + super::route_timing::MAX_AUTHENTICATION_DEADLINE;
        let result = poll_before(
            deadline,
            std::pin::pin!(
                self.privacy_dial_inner(addr, expected, priority, purpose, admission, deadline)
            ),
        )
        .await
        .unwrap_or_else(|| Err(DialFailure::DialDeadline.transport()));
        if result
            .as_ref()
            .is_err_and(|error| DialFailure::classify(error) == Some(DialFailure::DialDeadline))
        {
            use crate::storage::work_summary::{Activity, activity};
            activity(Activity::DialDeadline);
        }
        result
    }

    async fn privacy_dial_inner(
        &self,
        addr: std::net::SocketAddr,
        expected: &PublicIdentity,
        priority: super::session_pool::AuthenticationPriority,
        purpose: DialPurpose<'_>,
        admission: super::session_pool::AuthenticationAdmission,
        deadline: tokio::time::Instant,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        #[cfg(test)]
        let mut timing = super::delivery_runtime::TestTiming::new("dial-own-presence");
        let live = super::session_pool::is_live_chat();
        let priority = if live
            || matches!(
                admission,
                super::session_pool::AuthenticationAdmission::Mailbox
            ) {
            super::session_pool::AuthenticationPriority::Control
        } else {
            priority
        };
        let mut addr = addr;
        addr.set_ip(crate::transport::net::canonical_peer_ip(addr.ip()));
        #[cfg(test)]
        timing.phase("dial-privacy-gate");
        #[cfg(test)]
        self.trace_account_client(expected, || "dial_privacy_gate_wait".into());
        let _operation = self.privacy.gate.read().await;
        #[cfg(test)]
        self.trace_account_client(expected, || "dial_privacy_gate_acquired".into());
        let own = self.own_presence();
        let transitions = self.own_account_transitions();
        #[cfg(test)]
        timing.phase("dial-admission");
        let announce = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .announcement(expected)
            .cloned();
        if !self.account_allowed(expected, announce.as_ref())
            && !self
                .group_member(expected)
                .map_err(|error| TransportError::Io(io::Error::other(error)))?
            && !self.group_departure_peer(expected)
        {
            return Err(TransportError::AdmissionDenied);
        }
        #[cfg(test)]
        self.trace_account_client(expected, || "dial_policy_admitted".into());
        let interactive = matches!(
            purpose,
            DialPurpose::Interactive | DialPurpose::DirectFile { .. }
        );
        let watch = purpose == DialPurpose::MailboxWatch;
        let relay = announce.as_ref().is_some_and(|a| a.post_office);
        let mut candidates = if let DialPurpose::Forum { serving } = purpose {
            self.forum_dial_candidates(expected, serving)
        } else {
            self.privacy_route_candidates(addr, expected, announce.as_ref())
        };
        // The general dialer also knows historical addresses. A live file
        // needs fresh discovery for each candidate, including staggered dials.
        let route_allowed = |candidate: std::net::SocketAddr| {
            // Recheck after admission and stagger waits, including preferred
            // routes and forced probes. Preserve explicitly supplied new targets.
            if !self.has_live_presence(expected, std::time::Instant::now()) {
                let guard = self.privacy.state.read().expect("privacy lock");
                let cached = guard
                    .as_ref()
                    .is_some_and(|state| state.routes.contains(expected, candidate.ip()));
                let probe = matches!(
                    purpose,
                    DialPurpose::ScheduledProbe | DialPurpose::ForcedProbe
                );
                if (cached || candidate != addr || probe)
                    && !guard.as_ref().is_some_and(|state| {
                        state
                            .proofs
                            .by_author(&expected.ed25519_pub)
                            .is_some_and(|proof| proof.post_office && proof.public() == *expected)
                    })
                {
                    return false;
                }
            }
            match purpose {
                DialPurpose::DirectFile { account, network } => {
                    self.direct_file_endpoint(expected, account, candidate, network)
                }
                _ => true,
            }
        };
        candidates.retain(|candidate| route_allowed(*candidate));
        let recipient_delivery = matches!(
            admission,
            super::session_pool::AuthenticationAdmission::RecipientDelivery
        );
        if recipient_delivery {
            let now = std::time::Instant::now();
            candidates
                .retain(|candidate| self.current_recipient_endpoint(*candidate, expected, now));
        }
        if candidates.is_empty() {
            return Err(TransportError::Noise("no peer route available".into()));
        }
        // A departed LAN endpoint may still accept TCP through a proxy/TUN but
        // never complete Noise. Give a second verified candidate a turn after
        // 200ms instead of serially spending a whole handshake deadline there.
        // Futures are owned here: returning/cancellation drops every loser.
        use futures_util::{StreamExt, stream::FuturesUnordered};
        let peer_account = announce.as_ref().and_then(Announce::account_id);
        let pacing = purpose.pacing(priority, admission);
        let waiting_for_socket = super::session_pool::DialGauge::default();
        let attempt = |candidate| {
            let waiting_for_socket = &waiting_for_socket;
            let peer_account = &peer_account;
            let own = own.as_ref();
            let transitions = transitions.as_slice();
            async move {
                let result = async {
                    let authentication_key = self.peer_endpoint_key(candidate, expected);
                    // A cooled alternate must not queue behind a protected dial.
                    // This hint can only decline work. Recheck after admission.
                    if pacing == HistoricalPacing::Speculative {
                        let now = std::time::Instant::now();
                        let network = *self.network_changes.borrow();
                        if self.sessions.slow_route_paused(&authentication_key, network, now) {
                            return Err(DialFailure::SlowRouteCooldown.transport());
                        }
                        if let Some(pause) = self.sessions.historical_probe_pause(&authentication_key, network, now)
                            && self.historical_route_candidate(candidate, expected, now)
                        {
                            return Err(pause.transport());
                        }
                    }
                    #[cfg(test)]
                    self.trace_account_client(expected, || {
                        "dial_authentication_admission_wait".into()
                    });
                    let _authentication = match (admission, priority) {
                        (super::session_pool::AuthenticationAdmission::PhoneSubmit | super::session_pool::AuthenticationAdmission::RouteProgress | super::session_pool::AuthenticationAdmission::RecipientDelivery, _) => {
                            self.sessions.authentication_admission_with_policy(
                                authentication_key.clone(), priority, admission,
                            ).await?
                        }
                        (_, super::session_pool::AuthenticationPriority::Ordinary) => {
                            self.sessions
                                .authentication_admission(authentication_key.clone())
                                .await?
                        }
                        (_, super::session_pool::AuthenticationPriority::Control) => {
                            self.sessions
                                .authentication_admission_priority(authentication_key.clone(), priority)
                                .await?
                        }
                    };
                    // Re-evaluate freshness after the per-endpoint wait. An
                    // old failure cannot suppress newly eligible discovery.
                    let now = std::time::Instant::now();
                    let historical = if recipient_delivery {
                        if self.current_recipient_endpoint(candidate, expected, now) {
                            false
                        } else {
                            return Err(TransportError::AdmissionDenied);
                        }
                    } else {
                        !interactive && self.historical_route_candidate(candidate, expected, now)
                    };
                    let probe_epoch = (self.privacy.generation.load(Ordering::Acquire), *self.network_changes.borrow());
                    if pacing == HistoricalPacing::Speculative
                        && self.sessions.slow_route_paused(&authentication_key, probe_epoch.1, now)
                    {
                        return Err(DialFailure::SlowRouteCooldown.transport());
                    }
                    let mut historical_attempt = if historical {
                        Some(self.sessions.historical_authentication(&authentication_key,
                            *self.network_changes.borrow(), pacing, std::time::Instant::now())?)
                    } else { None };
                    let _historical = historical
                        .then(|| self.sessions.historical_dial())
                        .transpose()?;
                    #[cfg(test)]
                    self.trace_account_client(expected, || {
                        "dial_authentication_admission_acquired_outbound_wait".into()
                    });
                    let waiting = waiting_for_socket.enter();
                    let mut permits = if watch {
                        self.sessions.watch_outbound().await?
                    } else if live {
                        self.sessions.live_outbound().await?
                    } else if matches!(admission, super::session_pool::AuthenticationAdmission::Mailbox) {
                        self.sessions.mail_outbound().await?
                    } else if matches!(admission, super::session_pool::AuthenticationAdmission::Receive) {
                        self.sessions.receive_outbound().await?
                    } else if recipient_delivery {
                        self.sessions.recipient_outbound().await?
                    } else if matches!(admission, super::session_pool::AuthenticationAdmission::PhoneSubmit) {
                        self.sessions.phone_outbound().await?
                    } else if historical && matches!(priority, super::session_pool::AuthenticationPriority::Ordinary) {
                        self.sessions.speculative_outbound().inspect_err(|_| {
                            self.observe_mailbox_work(super::work_observation::reason::HISTORICAL_PRESSURE, None);
                        })?
                    } else {
                        self.sessions.outbound().await?
                    };
                    #[cfg(test)]
                    self.trace_account_client(expected, || "dial_outbound_acquired".into());
                    if !watch {
                        permits.push(self.sessions.peer_socket(expected, relay)?);
                    }
                    drop(waiting);
                    let started = std::time::Instant::now();
                    let mut tcp_ready = None;
                    let budget = self.sessions.authentication_timeout(expected, candidate);
                    let armed = started.elapsed();
                    let until = (tokio::time::Instant::now() + budget).min(deadline);
                    let outcome = poll_before(
                        until,
                        std::pin::pin!(async {
                            if !route_allowed(candidate) {
                                return Err(TransportError::AdmissionDenied);
                            }
                            let stream = {
                                let _connecting = (!watch).then(|| self.sessions.connecting());
                                let budget = purpose.connect_budget(historical, pacing, || {
                                    self.sessions.short_connect_retry(&authentication_key, probe_epoch.1, std::time::Instant::now())
                                });
                                // Synchronous policy checks can outlast the poll's budget.
                                if tokio::time::Instant::now() >= until {
                                    return Err(DialFailure::DialDeadline.transport());
                                }
                                #[cfg(test)]
                                self.trace_account_client(expected, || "dial_tcp_connect_begin".into());
                                let connection = budget.connect(TcpStream::connect(candidate)).await;
                                if historical && purpose == DialPurpose::ScheduledProbe
                                    && connection.as_ref().is_err_and(|e| matches!(e.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::TimedOut))
                                    && self.historical_route_candidate(candidate, expected, std::time::Instant::now())
                                    && let Some(state) = self.privacy.state.write().expect("privacy lock").as_mut()
                                {
                                    state.routes.failed_probe(expected, candidate.ip(), candidate.port(), probe_epoch);
                                }
                                connection?
                            };
                            tcp_ready = Some(started.elapsed());
                            let recovering = self.privacy.state.read().expect("privacy lock").as_ref()
                                .is_some_and(|state| state.routes.has_failure(expected, candidate.ip()));
                            if recovering && let Some(state) = self.privacy.state.write().expect("privacy lock").as_mut() {
                                state.routes.clear_failure(expected, candidate.ip());
                            }
                            let connected = std::time::Instant::now();
                            if live {
                                crate::transport::diagnostics::record_message(|m| m.chat_connect.observe(connected.duration_since(started)));
                            }
                            let _authenticating = (!watch).then(|| self.sessions.authenticating());
                            #[cfg(test)]
                            self.trace_account_client(expected, || "dial_tcp_connect_end".into());
                            #[cfg(test)]
                            self.trace_account_client(expected, || {
                                format!(
                                    "dial_socket_ports={:?}",
                                    (
                                        stream.local_addr().ok().map(|addr| addr.port()),
                                        stream.peer_addr().ok().map(|addr| addr.port())
                                    )
                                )
                            });
                            stream.set_nodelay(true)?;
                            crate::transport::net::set_tcp_keepalive(&stream);
                            if let DialPurpose::Forum { serving } = purpose
                                && (!self.forum_host_available() || !self.direct_socket_eligible(stream.local_addr()?, stream.peer_addr()?, expected, peer_account.as_deref(), self.forum_effective_scope(serving))) {
                                return Err(TransportError::AdmissionDenied);
                            }
                            let publicly_visible = self.publicly_visible_at(stream.peer_addr()?);
                            if tokio::time::Instant::now() >= until {
                                return Err(DialFailure::DialDeadline.transport());
                            }
                            #[cfg(test)]
                            self.trace_account_client(expected, || "dial_noise_begin".into());
                            let channel = SecureChannel::connect_with_transitions(
                                stream,
                                &self.identity,
                                Some(expected),
                                own,
                                publicly_visible,
                                transitions,
                            )
                            .await;
                            if live && channel.is_ok() {
                                crate::transport::diagnostics::record_message(|m| m.chat_authentication.observe(connected.elapsed()));
                            }
                            channel
                        }),
                    )
                    .await;
                    let returned = started.elapsed();
                    // An aggregate expiry or a poll that ran across the
                    // deadline is not evidence of a stalled remote route.
                    let now = tokio::time::Instant::now();
                    if now >= deadline || (outcome.is_some() && now >= until) {
                        return Err(DialFailure::DialDeadline.transport());
                    }
                    let expired = outcome.is_none();
                    let result = outcome.unwrap_or_else(|| {
                        self.sessions.authentication_timed_out(expected, candidate);
                        Err(DialFailure::RemoteTimeout.transport())
                    });

                    if let Some(attempt) = &mut historical_attempt {
                        attempt.complete(result.is_ok(), std::time::Instant::now());
                        if result.is_err() {
                            use crate::storage::work_summary::{Activity, activity};
                            if purpose == DialPurpose::ScheduledProbe {
                                activity(Activity::HistoricalScheduled);
                            }
                            if tcp_ready.is_none() {
                                activity(Activity::HistoricalConnect);
                            }
                        }
                    }
                    #[cfg(test)]
                    self.trace_account_client(expected, || {
                        format!(
                            "dial_noise_end ok={} outcome={:?}",
                            result.is_ok(),
                            super::account_session::client_transport_outcome(&result)
                        )
                    });
                    let elapsed = started.elapsed();
                    if let Err(error) = &result
                        && should_pause_slow_route(error, elapsed, tcp_ready, historical, pacing)
                    {
                        self.sessions.note_slow_route(&authentication_key, probe_epoch.1, tcp_ready, std::time::Instant::now());
                    }
                    if elapsed >= SLOW_AUTHENTICATION {
                        if result.is_err() {
                            use crate::storage::work_summary::{Activity, activity};
                            activity(match (historical, tcp_ready.is_some()) {
                                (true, true) => Activity::SlowCachedHandshake,
                                (true, false) => Activity::SlowCachedConnect,
                                (false, true) => Activity::SlowHandshake,
                                (false, false) => Activity::SlowConnect,
                            });
                        }
                        let timing = super::session_pool::AuthenticationTiming {
                            elapsed, budget, armed, tcp_ready, returned, expired,
                        };
                        if let Some(summary) = self.sessions.observe_slow_authentication(timing, result.is_ok(), historical, interactive) {
                            let peak = summary.longest;
                            log::warn!(target: "mesh_talk::delivery",
                                "slow peer authentication summary attempts={} failures={} historical={} max_elapsed_ms={} interactive={} peak_budget_ms={} peak_armed_ms={} peak_tcp_ready={} peak_tcp_ms={} peak_returned_ms={} peak_expired={}",
                                summary.attempts, summary.failures, summary.historical, peak.elapsed.as_millis(), interactive,
                                peak.budget.as_millis(), peak.armed.as_millis(), peak.tcp_ready.is_some(),
                                peak.tcp_ready.unwrap_or_default().as_millis(), peak.returned.as_millis(), peak.expired);
                        }
                    }
                    result.map(|channel| (channel, permits, started.elapsed()))
                }
                .await;
                (candidate, result)
            }
        };
        let mut candidates = candidates.into_iter().peekable();
        let mut attempts = FuturesUnordered::new();
        if let Some(candidate) = candidates.next() {
            attempts.push(attempt(candidate));
        }
        // Poll the first route immediately. Arm a deadline only while a
        // second route can race it, including after local admission waits.
        const STAGGER: Duration = Duration::from_millis(200);
        let mut next_race = tokio::time::Instant::now() + STAGGER;
        let mut last_error = TransportError::Noise("no peer route available".into());
        let mut successful = None;
        let mut shared_pressure = None;
        while !attempts.is_empty() {
            // One poll may admit more than one wave of immediately ready routes.
            if tokio::time::Instant::now() >= deadline {
                return Err(DialFailure::DialDeadline.transport());
            }
            tokio::select! {
                result = attempts.next() => {
                    let Some((candidate, result)) = result else { break };
                    match result {
                        Ok((channel, permits, elapsed)) => {
                            successful = Some((candidate, channel, permits, elapsed));
                            break;
                        }
                        Err(error) => {
                            // Changing routes cannot bypass the same exhausted pool.
                            // Let the other in-flight attempt finish, without starting
                            // a new wave or losing local backpressure on a later error.
                            if DialFailure::shared_budget_exhausted(&error) {
                                shared_pressure = Some(error);
                                continue;
                            }
                            last_error = error;
                            if shared_pressure.is_none() && waiting_for_socket.active() == 0 && let Some(candidate) = candidates.next() {
                                attempts.push(attempt(candidate));
                            }
                        }
                    }
                }
                _ = async { tokio::time::sleep_until(next_race).await },
                    if shared_pressure.is_none() && attempts.len() < 2 && candidates.peek().is_some() => {
                    next_race = tokio::time::Instant::now() + STAGGER;
                    // A route race helps with a slow endpoint, not a local FIFO.
                    // Keep ticking so a newly admitted slow socket can still race.
                    if waiting_for_socket.active() == 0 {
                        attempts.push(attempt(candidates.next().expect("candidate available")));
                    }
                }
            }
        }
        drop(attempts);
        if tokio::time::Instant::now() >= deadline {
            return Err(DialFailure::DialDeadline.transport());
        }
        let requested_addr = addr;
        let (addr, mut channel, permits, elapsed) =
            successful.ok_or(shared_pressure.unwrap_or(last_error))?;
        channel.retain_connection_permits(permits);
        #[cfg(test)]
        timing.phase("dial-proof-validation");
        #[cfg(test)]
        self.trace_account_client(expected, || "dial_proof_validation_begin".into());
        self.apply_account_transition(channel.verified_peer())?;
        let generation = self.privacy.generation.load(Ordering::SeqCst);
        #[cfg(test)]
        timing.phase("dial-remember-peer");
        self.remember_peer_with_visibility(
            channel.peer_identity(),
            channel.peer_announcement(),
            addr.ip(),
            channel.peer_publicly_visible(),
        )?;
        self.observe_sibling_availability(channel.peer_identity());
        self.preferred_routes
            .lock()
            .expect("routes lock not poisoned")
            .insert(expected.user_id(), addr);
        self.guard_channel(&mut channel, generation);
        self.sessions
            .authentication_succeeded(expected, addr, elapsed);
        self.note_dialed_route(requested_addr, &channel);
        #[cfg(test)]
        timing.finish();
        #[cfg(test)]
        self.trace_account_client(expected, || "dial_complete".into());
        Ok(channel)
    }
    #[cfg(test)]
    pub(in crate::node) async fn privacy_accept(
        &self,
        stream: TcpStream,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        let permits = self.sessions.inbound().await?;
        self.privacy_accept_with_permits(stream, permits).await
    }

    pub(in crate::node) async fn privacy_accept_with_permits(
        &self,
        stream: TcpStream,
        mut permits: Vec<tokio::sync::OwnedSemaphorePermit>,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        #[cfg(test)]
        let mut timing = super::delivery_runtime::TestTiming::new("accept-tcp-ready");
        #[cfg(test)]
        timing.socket(&stream);
        #[cfg(test)]
        let observer_socket_ports = (
            stream.local_addr().ok().map(|addr| addr.port()),
            stream.peer_addr().ok().map(|addr| addr.port()),
        );
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            format!("responder_tcp_ready socket_ports={observer_socket_ports:?}")
        });
        let endpoint = stream.peer_addr()?;
        let ip = endpoint.ip();
        stream.set_nodelay(true)?;
        crate::transport::net::set_tcp_keepalive(&stream);
        #[cfg(test)]
        timing.phase("accept-own-presence");
        #[cfg(test)]
        timing.phase("accept-privacy-gate");
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            format!("responder_privacy_gate_wait socket_ports={observer_socket_ports:?}")
        });
        let _operation = self.privacy.gate.read().await;
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            format!("responder_privacy_gate_acquired socket_ports={observer_socket_ports:?}")
        });
        let own = self.own_presence();
        let transitions = self.own_account_transitions();
        let publicly_visible = self.publicly_visible_at(endpoint);
        #[cfg(test)]
        timing.phase("accept-noise-presence");
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            format!("responder_noise_begin socket_ports={observer_socket_ports:?}")
        });
        let admission_error = std::sync::Mutex::new(None);
        let channel_result = poll_before(
            tokio::time::Instant::now() + super::route_timing::MAX_AUTHENTICATION_DEADLINE,
            std::pin::pin!(SecureChannel::accept_with_transitions(
                stream,
                &self.identity,
                own.as_ref(),
                publicly_visible,
                &transitions,
                |peer| match self.admitted(peer) {
                    Ok(allowed) => {
                        allowed
                            || self
                                .pairing_retry_allowed(peer.public_identity(), peer.announcement())
                    }
                    Err(error) => {
                        *admission_error.lock().expect("admission error lock") = Some(error);
                        false
                    }
                },
            )),
        )
        .await
        .ok_or_else(|| TransportError::Noise("accept timed out".into()));
        if let Some(error) = admission_error.into_inner().expect("admission error lock") {
            return Err(TransportError::Io(io::Error::other(error)));
        }
        let mut channel = channel_result??;
        #[cfg(test)]
        timing.phase("accept-remember-peer");
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            format!("responder_noise_end socket_ports={observer_socket_ports:?}")
        });
        let relay = channel.peer_announcement().is_some_and(|a| a.post_office);
        permits.push(self.sessions.peer_socket(channel.peer_identity(), relay)?);
        channel.retain_connection_permits(permits);
        if self.pairing_retry_allowed(channel.peer_identity(), channel.peer_announcement()) {
            channel.restrict_to_pairing();
        } else {
            self.apply_account_transition(channel.verified_peer())?;
            self.remember_peer_with_visibility(
                channel.peer_identity(),
                channel.peer_announcement(),
                ip,
                channel.peer_publicly_visible(),
            )?;
            self.observe_sibling_availability(channel.peer_identity());
        }
        let generation = self.privacy.generation.load(Ordering::SeqCst);
        self.guard_channel(&mut channel, generation);
        #[cfg(test)]
        timing.finish();
        Ok(channel)
    }
}

#[cfg(test)]
#[path = "privacy_runtime_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "session_pool_tests.rs"]
mod session_pool_tests;

#[cfg(test)]
#[path = "group_membership_query_tests.rs"]
mod group_membership_query_tests;
