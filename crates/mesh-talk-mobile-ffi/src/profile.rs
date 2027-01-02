//! Profile operations run on the host's serialized I/O dispatcher. Opening
//! storage never binds a socket. A single participant owns every LAN task.
use super::profiles::{LocalProfile, LocalProfiles, PhoneStore};
use super::{MobileChanges, MobileError, PhoneIdentity, Result, login::LocalLogin};
use mesh_talk_core::{
    discovery::{DiscoveryVisibility, Roster},
    identity::{account_keystore, keystore, user::User},
    node::{
        BoundedNodeOpenRequest, NameDirectory, NetworkAssistance, Node, OptionalFeature,
        ParticipantConfig, ParticipantRuntime, PreparedParticipant, ReceptionConsumer,
        ReceptionCursor, ReceptionLimit,
    },
    storage::profile::ProfileStorageLease,
    transport::net::bind_dual_stack_listener,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::runtime::Runtime;
use zeroize::Zeroizing;

// A private Android profile has exactly one native UI consumer. Use the
// existing native UI slot in the on-disk schema. No desktop shares this file.
const UI: ReceptionConsumer = ReceptionConsumer::Desktop;

pub(super) struct State {
    pub password: Zeroizing<String>,
    pub login: Option<LocalLogin>,
    pub security_editor: std::sync::Weak<super::MobileSecurity>,
    pub name: String,
    pub names: Arc<Mutex<NameDirectory>>,
    pub appearance: Option<super::appearance::AppearanceStore>,
    pub trust: Option<super::trust::DeviceTrust>,
    pub node: Arc<Node>,
    pub lan: Option<ParticipantRuntime>,
    pub offices: super::OfficePolicy,
    pub conference: std::sync::Weak<super::MobileConference>,
    pub call_ice: std::sync::Weak<super::CallIceSetup>,
    pub group_creation: std::sync::Weak<std::sync::atomic::AtomicBool>,
    pub drive_read: std::sync::Weak<super::DriveRead>,
    pub transfer: std::sync::Weak<super::MobileTransfer>,
    visibility: Option<Arc<DiscoveryVisibility>>,
    pub draft_base: Option<(String, Option<mesh_talk_core::node::DocumentVersion>)>,
    pub contacts: super::chat::Contacts,
    pub submissions: Option<super::chat::Submissions>,
    pub timers: Option<super::chat::TextTimers>,
    pub follow_ups: Option<super::chat::FollowUps>,
    pub retention: super::chat::HistoryRetention,
    pub reads: Option<super::chat::Reads>,
    pub alerts: Option<super::chat::MessageAlerts>,
    pub call_slots: Arc<tokio::sync::Semaphore>,
    pub favorites: tokio::sync::watch::Receiver<u64>,
    pub roster: Arc<Mutex<Roster>>,
    pub activity: Option<super::device_activity::Activity>,
    pub(super) cursor: ReceptionCursor,
    pub flush_slots: Arc<tokio::sync::Semaphore>,
    pub profile: LocalProfile,
}

fn profile<T>(_: T) -> MobileError {
    MobileError::Profile
}
fn network<T>(_: T) -> MobileError {
    MobileError::Network
}

fn open_store(
    dir: &Path,
    password: &str,
    roster: Arc<Mutex<Roster>>,
    create: bool,
) -> Result<Arc<Node>> {
    let device = dir.join("identity.keystore");
    let account = dir.join("account.keystore");
    if !create && (!device.is_file() || !account.is_file()) {
        return Err(MobileError::Profile);
    }
    let lease = ProfileStorageLease::acquire(dir).map_err(profile)?;
    lease.validate_identity_sources(&device).map_err(profile)?;
    let (identity, account) = if create {
        (
            keystore::load_or_create(&device, password).map_err(profile)?,
            account_keystore::load_or_create(&account, password).map_err(profile)?,
        )
    } else {
        (
            keystore::load(&device, password).map_err(profile)?,
            account_keystore::load(&account, password).map_err(profile)?,
        )
    };
    Node::open_bounded_with_profile_lease(
        lease,
        BoundedNodeOpenRequest {
            identity,
            account,
            roster,
            log_path: &dir.join("messages.log"),
            sent_path: &dir.join("sent.log"),
            password,
        },
    )
    .map_err(profile)
}

impl State {
    pub fn open(
        root: PathBuf,
        password: Zeroizing<String>,
        new_name: Option<String>,
        alias: Option<String>,
    ) -> Result<Self> {
        if password.len() < 8 {
            return Err(MobileError::InvalidInput);
        }
        let Some(name) = new_name else {
            let state = Self::resume(PhoneStore::legacy(&root)?, password, None)?;
            // A recovered adoption can publish a new login, never a new session.
            if state.login.is_some() {
                return Err(MobileError::Profile);
            }
            return Ok(state);
        };
        let name = User::validate_display_name(&name).ok_or(MobileError::InvalidInput)?;
        if alias.as_ref().is_some_and(|a| !User::validate_username(a)) {
            return Err(MobileError::InvalidInput);
        }
        let store = PhoneStore::acquire(&root)?;
        if let Some(alias) = alias.as_deref() {
            store.available(None, Some(alias), None)?;
        } else if LocalProfiles::inspect(&root)?.any() {
            return Err(MobileError::Profile);
        }
        let mut login = None;
        let storage = alias
            .as_ref()
            .map(|_| Zeroizing::new(mesh_talk_app::storage_password()));
        let stage = tempfile::tempdir_in(&root).map_err(profile)?;
        let node_password = storage.as_ref().unwrap_or(&password);
        let node = open_store(stage.path(), node_password, Default::default(), true)?;
        node.set_profile_display_name(&name).map_err(profile)?;
        if let Some(alias) = alias {
            login = Some(LocalLogin::install(
                stage.path(),
                &node,
                node_password,
                &alias,
                &password,
                &name,
                || Ok(()),
            )?);
        }
        node.close_profile().map_err(profile)?;
        let dir = store.destination(stage.path())?;
        fs::rename(stage.path(), &dir).map_err(profile)?;
        Self::resume(store.select(dir), storage.unwrap_or(password), login)
    }

    pub fn resume(
        selected: LocalProfile,
        password: Zeroizing<String>,
        mut login: Option<LocalLogin>,
    ) -> Result<Self> {
        let dir = &selected.directory;
        let roster = Arc::new(Mutex::new(Roster::default()));
        let node = open_store(dir, &password, roster.clone(), false)?;
        super::chat::attachments::clear_staging(dir)?;
        super::adoption::recover_rekey(&selected, &node, &password, &mut login)?;
        if login.is_none()
            && node.account_access_snapshot().is_some()
            && !super::adoption::pending(dir)?
        {
            return Err(MobileError::Profile);
        }
        let names = NameDirectory::open(&dir.join("names.log"), &password).map_err(profile)?;
        let name = node
            .account_display_name(&node.account_id())
            .map_err(profile)?
            .ok_or(MobileError::Profile)?;
        node.initialize_physical_lan_only(true);
        let offices = super::OfficePolicy::default();
        offices.apply(&node);
        node.set_network_assistance(NetworkAssistance {
            enabled: false,
            messages: false,
            files: false,
            receive_messages: false,
            receive_files: false,
            receive_calls: false,
            ..Default::default()
        });
        use OptionalFeature::*;
        for feature in [Forum, Moments, Status, Drive, DriveSharing] {
            node.set_optional_feature(feature, false);
        }
        let cursor = node.reception_resume(UI).map_err(profile)?;
        let mut state = Self {
            profile: selected,
            password,
            login,
            security_editor: std::sync::Weak::new(),
            favorites: node.subscribe_message_favorite_changes(),
            node,
            name,
            names: Arc::new(Mutex::new(names)),
            appearance: None,
            follow_ups: None,
            trust: None,
            lan: None,
            offices,
            conference: std::sync::Weak::new(),
            call_ice: std::sync::Weak::new(),
            group_creation: std::sync::Weak::new(),
            drive_read: std::sync::Weak::new(),
            transfer: std::sync::Weak::new(),
            visibility: None,
            draft_base: None,
            contacts: Default::default(),
            submissions: None,
            timers: None,
            retention: Default::default(),
            reads: None,
            alerts: None,
            call_slots: Arc::new(tokio::sync::Semaphore::new(8)),
            cursor,
            roster,
            activity: None,
            flush_slots: Arc::new(tokio::sync::Semaphore::new(2)),
        };
        state.recover_switch()?;
        state.install_history_retention()?;
        state.load_device_trust();
        if state.login.is_none() && state.node.account_access_snapshot().is_some() {
            return Err(MobileError::Profile);
        }
        Ok(state)
    }

    pub fn identity(&self) -> PhoneIdentity {
        PhoneIdentity {
            display_name: self.name.clone(),
            login_name: self.login.as_ref().map(|login| login.alias.clone()),
            device_id: self.node.user_id(),
            account_id: self.node.account_id(),
            connected: self
                .lan
                .as_ref()
                .is_some_and(ParticipantRuntime::discovery_available),
            invisible: self.node.privacy_snapshot().invisible,
            routed: self.lan.is_some() && !self.node.physical_lan_only(),
            offices: self.offices.clone(),
        }
    }

    pub(super) fn offline_routes(&mut self) -> Result<()> {
        if self.visibility.is_none() {
            let visibility = Arc::new(DiscoveryVisibility::new(false));
            self.node
                .restore_offline_privacy(
                    &self.profile.directory,
                    &self.password,
                    visibility.clone(),
                )
                .map_err(|_| MobileError::Unavailable)?;
            self.visibility = Some(visibility);
        }
        Ok(())
    }

    pub fn connect(&mut self, runtime: &Runtime, discovery_port: u16) -> Result<()> {
        let listener = runtime
            .block_on(bind_dual_stack_listener(0))
            .map_err(network)?;
        let own = self
            .node
            .signed_announce(&self.name, listener.local_addr().map_err(network)?.port());
        let visibility = self
            .visibility
            .clone()
            .unwrap_or_else(|| Arc::new(DiscoveryVisibility::new(false)));
        let prepared = PreparedParticipant::prepare(
            self.node.clone(),
            listener,
            visibility.clone(),
            ParticipantConfig {
                discovery_port,
                candidate_source: None,
            },
        )
        .map_err(network)?;
        if self.visibility.is_some() {
            self.node.update_presence(&own).map_err(profile)?;
        } else {
            self.node
                .configure_privacy(
                    &self.profile.directory,
                    &self.password,
                    &own,
                    visibility.clone(),
                )
                .map_err(profile)?;
            self.visibility = Some(visibility);
        }
        self.node
            .set_device_hostname(Some(self.node.device_label().display()))
            .map_err(profile)?;
        let mut participant = prepared.launch_with_account_access(&self.name);
        participant.register_host_task(self.node.spawn_profile_publisher(Arc::clone(&self.names)));
        self.lan = Some(participant);
        Ok(())
    }

    pub fn observe(&mut self, changes: Arc<dyn MobileChanges>) {
        let mut ui = self.node.subscribe_desktop_ui_changes();
        let mut previous = *ui.borrow_and_update();
        let mut roster = self.node.subscribe_roster_changes();
        let mut access = self.node.subscribe_account_access();
        let mut documents = self.node.subscribe_account_documents();
        let mut favorites = self.favorites.clone();
        let mut groups = self.node.subscribe_channel_changes();
        let mut files = self.node.subscribe_file_changes();
        let mut devices = self.node.subscribe_linked_devices();
        let mut profile = self.node.subscribe_own_account_profile_changes();
        let Some(lan) = self.lan.as_mut() else { return };
        lan.register_host_task(tokio::spawn(async move {
            loop {
                let closed = tokio::select! {
                    result = documents.changed() => result.is_err(),
                    result = files.changed() => {
                        if result.is_err() { break; }
                        changes.files_changed();
                        continue;
                    },
                    result = groups.recv() => matches!(result, Err(tokio::sync::broadcast::error::RecvError::Closed)),
                    result = favorites.changed() => result.is_err(),
                    result = access.changed() => result.is_err(),
                    result = devices.changed() => result.is_err(),
                    result = profile.changed() => result.is_err(),
                    result = ui.changed() => {
                        if result.is_err() {
                            break;
                        }
                        let latest = *ui.borrow_and_update();
                        previous.sync_status = latest.sync_status;
                        let only_sync = previous == latest;
                        previous = latest;
                        if only_sync {
                            changes.devices_changed();
                            continue;
                        }
                        false
                    },
                    result = roster.changed() => result.is_err(),
                };
                if closed {
                    break;
                }
                changes.changed();
            }
        }));
    }

    // Take the cut before producing the view. A wake racing the projection
    // remains pending and cannot be accidentally acknowledged by this turn.
    pub fn refresh(
        &mut self,
        project: impl FnOnce(&mut Self) -> Result<super::chat::Inbox>,
    ) -> Result<super::chat::Inbox> {
        self.apply_login()?;
        if let Some(name) = self
            .node
            .account_display_name(&self.node.account_id())
            .map_err(profile)?
            && self.name != name
        {
            if let Some(lan) = &self.lan {
                lan.set_display_name(&name).map_err(network)?;
            }
            self.name = name;
        }
        let head = self.node.reception_head().map_err(profile)?;
        let (recovered, reviewing) = self.prepare_reads(self.cursor)?;
        let mut acknowledge = recovered;
        let mut full = false;
        if recovered.is_none() && head != self.cursor {
            // An opt-in can fall in the middle of the unacknowledged
            // prefix. Never mix the two sides of it in one reception page.
            let through = self
                .alerts
                .as_ref()
                .map_or(head, |a| a.through(self.cursor, head));
            let page = self
                .node
                .reception_page(self.cursor, Some(through), ReceptionLimit::default())
                .map_err(profile)?;
            if self.include_arrivals(&page)? {
                acknowledge = Some(page.next);
            } else {
                full = true;
            }
        }
        let mut inbox = project(self)?;
        inbox.unread_full = full;
        if self.lan.is_some() {
            self.observe_devices(
                self.node
                    .linked_devices()
                    .into_iter()
                    .map(|d| d.public.user_id()),
            );
        }
        if let Some(next) = acknowledge {
            self.node
                .acknowledge_reception(UI, self.cursor, next)
                .map_err(profile)?;
            self.cursor = next;
        }
        self.project_alerts(&mut inbox);
        inbox.more = reviewing || (!full && self.cursor != head);
        self.receive_calls(&mut inbox)?;
        Ok(inbox)
    }

    pub fn stop(
        self,
        runtime: &Runtime,
    ) -> Result<(LocalProfile, Zeroizing<String>, Option<LocalLogin>)> {
        self.retire(runtime, true)
    }

    pub(super) fn retire(
        mut self,
        runtime: &Runtime,
        reconcile: bool,
    ) -> Result<(LocalProfile, Zeroizing<String>, Option<LocalLogin>)> {
        self.cancel_security_editor();
        self.retire_conference();
        self.node
            .set_optional_feature(OptionalFeature::DriveSharing, false);
        self.retire_drive_read();
        self.retire_ice();
        if let Some(transfer) = self.transfer.upgrade() {
            transfer.retire();
        }
        if let Some(live) = self.group_creation.upgrade() {
            live.store(false, std::sync::atomic::Ordering::Release);
        }
        self.node.stop_linking();
        if let Some(participant) = self.lan.take() {
            runtime.block_on(participant.stop());
        }
        let applied = if reconcile {
            self.apply_login()
        } else {
            Ok(false)
        };
        if let Some(mut activity) = self.activity.take() {
            activity.flush();
        }
        drop(self.names);
        self.node.close_profile().map_err(profile)?;
        applied?;
        Ok((self.profile, self.password, self.login))
    }
}
