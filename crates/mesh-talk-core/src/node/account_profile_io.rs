//! Durable ordinary profiles and automatic authenticated publication.
use super::account_profile_data::IndexedAccountProfileStore;
use super::*;
use crate::discovery::roster::PeerRecord;
use crate::eventlog::LogError;
use crate::node::profile::ProfilePayload;

enum AvatarUpdate {
    Preserve,
    Replace(Option<Vec<u8>>),
}

impl Node {
    /// Presentation-only identity lookup, including retained verified routes.
    /// Never use a display name as authentication or delivery authority.
    pub fn peer_display_identity(&self, device: &str) -> (Option<String>, Option<String>) {
        let peer = self.routing_peer(device);
        let historical = if peer.is_none() {
            self.historical_dm_peers()
                .into_iter()
                .find(|proof| proof.public().user_id() == device)
        } else {
            None
        };
        let account = peer
            .as_ref()
            .and_then(|peer| peer.account_id.clone())
            .or_else(|| historical.as_ref().and_then(|proof| proof.account_id()));
        let name = account
            .as_deref()
            .and_then(|account| self.account_display_name(account).ok().flatten())
            .or_else(|| peer.map(|peer| peer.name))
            .or_else(|| historical.map(|proof| proof.name));
        (account, name)
    }

    /// Point lookup for host presentation; does not enumerate or replay groups.
    pub fn channel_display_name(&self, channel: crate::eventlog::ConversationId) -> Option<String> {
        self.channels
            .lock()
            .expect("channels mutex not poisoned")
            .state(&channel)
            .map(|state| state.name().to_owned())
    }

    /// Best known presentation name for an account, including offline contacts.
    /// Names are descriptive and may be shared by different account identities.
    pub fn account_display_name(&self, account_id: &str) -> Result<Option<String>, LogError> {
        if let Some(name) = self.profile_display_name(account_id)?
            && !name.trim().is_empty()
        {
            return Ok(Some(name));
        }
        let live = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .peers();
        if let Some(peer) = live
            .into_iter()
            .filter(|peer| {
                !peer.post_office
                    && peer.account_id.as_deref() == Some(account_id)
                    && !peer.name.trim().is_empty()
            })
            .max_by_key(|peer| (peer.last_seen, peer.public.user_id()))
        {
            return Ok(Some(peer.name));
        }
        // Historical signed announcements remain descriptive after presence expires.
        // With no current profile or live device, choose a stable known name.
        Ok(self
            .historical_dm_peers()
            .into_iter()
            .filter(|proof| {
                proof.account_id().as_deref() == Some(account_id) && !proof.name.trim().is_empty()
            })
            .map(|proof| proof.name)
            .min())
    }

    /// Observe committed changes to this account's current signed profile.
    pub fn subscribe_own_account_profile_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.profiles
            .lock()
            .expect("profiles mutex not poisoned")
            .subscribe_own_changes(self.account_id())
    }

    fn profiles_for_name_lookup(&self) -> std::sync::MutexGuard<'_, IndexedAccountProfileStore> {
        #[cfg(test)]
        if let Some(hook) = self.profile_read_hook.lock().unwrap().take() {
            hook();
        }
        self.profiles.lock().expect("profiles mutex not poisoned")
    }

    pub(in crate::node) fn profile_display_name(
        &self,
        account_id: &str,
    ) -> Result<Option<String>, LogError> {
        self.profiles_for_name_lookup().display_name(account_id)
    }

    /// One inventory selects at most 256 devices. Do not retain a profile
    /// guard while consulting the directory or verifying discovery fallbacks.
    pub(in crate::node) fn profile_display_names<'a>(
        &self,
        accounts: impl Iterator<Item = &'a str>,
    ) -> Result<std::collections::BTreeMap<String, String>, LogError> {
        let mut ids: Vec<_> = accounts.collect();
        ids.sort_unstable();
        ids.dedup();
        let mut names = std::collections::BTreeMap::new();
        for page in ids.chunks(super::account_profile_data::indexed::NAME_PAGE) {
            let rows = self.profiles_for_name_lookup().display_names_page(page)?;
            names.extend(rows);
        }
        Ok(names)
    }

    /// Return the signed nickname for the current account. During periodic
    /// repair, pass the name only if both local projections already agree.
    /// None means the card is missing or no projection change is needed.
    pub fn own_profile_name_for_projection(
        &self,
        projected: Option<&str>,
    ) -> Result<Option<String>, LogError> {
        self.profiles
            .lock()
            .expect("profiles mutex not poisoned")
            .name_for_projection(&self.account_id(), projected)
    }

    pub fn account_profile(&self, account_id: &str) -> Result<Option<AccountProfile>, LogError> {
        self.profiles
            .lock()
            .expect("profiles mutex not poisoned")
            .get(account_id)
    }

    /// Frozen compatibility records are readable for old events and backups only.
    pub fn trust_card(&self, account_id: &str) -> Result<Option<TrustCard>, LogError> {
        self.trust_cards
            .lock()
            .expect("legacy cards mutex not poisoned")
            .get(account_id)
    }

    fn publication_avatar(&self, profile: &AccountProfile) -> ProfilePayload {
        // The avatar owner reconstructs a signed, avatar-only payload on load
        // and projection. Equal revisions can disagree during repair.
        self.account_profiles
            .current()
            .filter(|value| {
                value.updated_at > profile.revision
                    || (value.updated_at == profile.revision
                        && value.account_ed25519_pub == profile.account_ed25519_pub
                        && value.avatar == profile.avatar)
            })
            .unwrap_or_else(|| {
                ProfilePayload::new(&self.account, profile.avatar.clone(), profile.revision)
            })
    }

    pub(super) fn prepare_account_profile_delivery(
        &self,
        peer: &PeerRecord,
        profile: &AccountProfile,
    ) -> Option<crate::eventlog::event::ConversationId> {
        self.prepare_profile_pair(peer, profile)
            .map(|ready| ready.conversation)
    }

    fn prepare_profile_pair(
        &self,
        peer: &PeerRecord,
        profile: &AccountProfile,
    ) -> Option<super::profile_io::PreparedProfile> {
        let legacy = self.publication_avatar(profile);
        let (conversation, parent) =
            self.prepare_profile_delivery_with_parent(peer, &profile.encode(), None)?;
        let (_, avatar) =
            self.prepare_profile_delivery_with_parent(peer, &legacy.encode(), Some(parent))?;
        let contact = !peer.post_office
            && peer
                .account_id
                .as_deref()
                .is_some_and(|account| account != self.account_id())
            && legacy.updated_at == profile.revision;
        Some(super::profile_io::PreparedProfile {
            conversation,
            contact: contact.then_some(super::profile_io::ContactProfileIds {
                pair: [parent, avatar],
                status: None,
            }),
        })
    }

    pub fn personal_status(&self, id: &str) -> Result<Option<(StatusText, u64)>, LogError> {
        if !self.feature_enabled(super::OptionalFeature::Status) {
            return Ok(None);
        }
        Ok(self
            .profiles
            .lock()
            .expect("profiles mutex")
            .status(id)?
            .and_then(|s| s.visible(super::node::now_millis())))
    }

    pub(super) fn notify_personal_status(&self, account_id: String) -> Result<(), NodeError> {
        let avatar = self.account_profiles.avatar(&account_id)?;
        let _ = self
            .profile_incoming
            .send(ReceivedProfile { account_id, avatar });
        Ok(())
    }

    pub fn set_personal_status(
        &self,
        display_name: String,
        value: Option<StatusText>,
    ) -> Result<(), NodeError> {
        if !self.feature_enabled(super::OptionalFeature::Status) {
            return Err(NodeError::InvalidInput("Personal status disabled".into()));
        }
        if value.as_ref().is_some_and(|text| !text.valid()) {
            return Err(NodeError::InvalidInput("Invalid personal status".into()));
        }

        let mut store = self.profiles.lock().expect("profiles mutex");
        if store.get(&self.account_id())?.is_none() {
            let bio = self
                .trust_card(&self.account_id())?
                .map(|c| c.bio)
                .unwrap_or_default();
            self.save_profile_local(&mut store, display_name, bio, AvatarUpdate::Preserve)?;
        }
        if !store.set_status(&self.account, value, super::node::now_millis())? {
            return Err(NodeError::InvalidInput("Status capacity exceeded".into()));
        }
        drop(store);
        self.notify_personal_status(self.account_id())
    }

    #[cfg(test)]
    pub(super) fn prepare_current_profile_delivery(
        &self,
        peer: &PeerRecord,
    ) -> Result<Option<crate::eventlog::event::ConversationId>, NodeError> {
        Ok(self
            .prepare_current_profile(peer)?
            .map(|ready| ready.conversation))
    }

    pub(super) fn prepare_current_profile(
        &self,
        peer: &PeerRecord,
    ) -> Result<Option<super::profile_io::PreparedProfile>, NodeError> {
        if let Some(profile) = self.account_profile(&self.account_id())? {
            let status = self
                .profiles
                .lock()
                .expect("profiles mutex")
                .status(&self.account_id())?;
            if let Some(s) = status.filter(|s| {
                self.feature_enabled(super::OptionalFeature::Status)
                    && s.publishable(super::node::now_millis())
            }) {
                let Some((_, id)) =
                    self.prepare_profile_delivery_with_parent(peer, &s.wire(), None)
                else {
                    return Ok(None);
                };
                let mut ready = self.prepare_profile_pair(peer, &profile);
                if let Some(contact) = ready.as_mut().and_then(|ready| ready.contact.as_mut()) {
                    contact.status = Some(id);
                }
                return Ok(ready);
            }
            return Ok(self.prepare_profile_pair(peer, &profile));
        }
        let Some(profile) = self.account_profiles.current() else {
            return Ok(None);
        };
        Ok(self
            .prepare_profile_delivery(peer, &profile.encode())
            .map(super::profile_io::PreparedProfile::history))
    }
    /// A pending current row survives failed projection and unrelated successful
    /// updates. The exact source change revision is acknowledged only afterwards.
    pub(super) fn project_account_profile(
        &self,
        store: &IndexedAccountProfileStore,
        profile: &AccountProfile,
    ) -> Result<bool, LogError> {
        let account = profile.account_id();
        let pending = store.projection_revision(&account)?;
        let applied = self.account_profiles.receive_account_profile(profile)?;
        if let Some(revision) = pending {
            store.acknowledge_projection(&account, revision)?;
        }
        // An earlier attempt may have committed the avatar and failed its ACK.
        // Successful repair still owes consumers a coalesced invalidation.
        Ok(applied || pending.is_some())
    }
    /// Commit text and photo as one signed revision. The version is the
    /// exact profile the editor read, including the tie-breaker when two
    /// devices wrote the same millisecond. None means another edit won.
    /// The participant publisher owns propagation and retry after commit.
    pub fn replace_own_profile_if_current(
        &self,
        expected: Option<&[u8; 64]>,
        display_name: String,
        bio: String,
        avatar: Option<Vec<u8>>,
    ) -> Result<Option<AccountProfile>, NodeError> {
        if crate::identity::user::User::validate_display_name(&display_name).as_deref()
            != Some(display_name.as_str())
        {
            return Err(NodeError::InvalidInput("invalid display name".into()));
        }
        let mut store = self.profiles.lock().expect("profiles mutex not poisoned");
        let current = store.get(&self.account_id())?;
        if current.as_ref().map(|value| &value.signature) != expected {
            return Ok(None);
        }
        if current.as_ref().and_then(|value| value.avatar.as_ref()) != avatar.as_ref()
            && avatar
                .as_ref()
                .is_some_and(|bytes| bytes.len() > super::MAX_PUBLISHED_AVATAR_BYTES)
        {
            return Err(NodeError::InvalidInput(
                "avatar exceeds publication limit".into(),
            ));
        }
        self.save_profile_local(&mut store, display_name, bio, AvatarUpdate::Replace(avatar))
            .map(Some)
    }

    /// Called under the publication lock. The profile is the durable intent;
    /// projection failures are repairable on retry/reopen before fanout resumes.
    fn save_profile_local(
        &self,
        store: &mut IndexedAccountProfileStore,
        display_name: String,
        bio: String,
        photo: AvatarUpdate,
    ) -> Result<AccountProfile, NodeError> {
        if display_name.trim().is_empty()
            || display_name.len() > 256
            || bio.len() > super::account_profile_data::MAX_BIO_BYTES
        {
            return Err(NodeError::InvalidInput(
                "profile text exceeds limits or has an empty name".into(),
            ));
        }
        let old = store.get(&self.account_id())?;
        if let Some(profile) = &old {
            self.project_account_profile(store, profile)?;
        }
        let avatar = match photo {
            AvatarUpdate::Preserve => self.account_profiles.avatar(&self.account_id())?,
            AvatarUpdate::Replace(avatar) => avatar,
        };
        if let Some(profile) = &old
            && profile.display_name == display_name
            && profile.bio == bio
            && profile.avatar == avatar
            && profile.created_at_ms == self.account.created_at_ms()
        {
            self.project_account_profile(store, profile)?;
            return Ok(profile.clone());
        }
        let last = old.as_ref().map_or(0, |value| value.revision).max(
            self.account_profiles
                .current()
                .map_or(0, |value| value.updated_at),
        );
        let revision = last
            .checked_add(1)
            .ok_or_else(|| NodeError::InvalidInput("account profile revision exhausted".into()))?
            .max(super::node::now_millis());
        let profile = AccountProfile::new(&self.account, revision, display_name, bio, avatar);
        if !store.record(profile.clone()).map_err(NodeError::Log)? {
            return Err(NodeError::InvalidInput(
                "incompatible or over-budget account profile".into(),
            ));
        }
        self.project_account_profile(store, &profile)?;
        let _ = self.profile_incoming.send(ReceivedProfile {
            account_id: self.account_id(),
            avatar: profile.avatar.clone(),
        });
        Ok(profile)
    }

    /// Keep the ordinary nickname and the signed profile together. Networking is
    /// picked up by the runtime's bounded revision-based publication scheduler.
    pub fn set_profile_display_name(&self, display_name: &str) -> Result<(), NodeError> {
        let mut store = self.profiles.lock().expect("profiles mutex not poisoned");
        let bio = store
            .get(&self.account_id())?
            .map(|profile| profile.bio)
            .or(self.trust_card(&self.account_id())?.map(|card| card.bio))
            .unwrap_or_default();
        self.save_profile_local(
            &mut store,
            display_name.to_string(),
            bio,
            AvatarUpdate::Preserve,
        )?;
        Ok(())
    }

    /// Compatibility entry point for authorized desktop nickname edits. The
    /// ordinary account-profile owner retains biography, avatar and metadata.
    pub fn set_account_display_name(&self, display_name: &str) -> Result<(), NodeError> {
        if crate::identity::user::User::validate_display_name(display_name).as_deref()
            != Some(display_name)
        {
            return Err(NodeError::InvalidInput("invalid display name".into()));
        }
        self.set_profile_display_name(display_name)
    }

    /// Biography edits derive the latest nickname inside the publication mutex;
    /// a concurrent ordinary rename cannot be overwritten by a stale UI read.
    pub async fn save_account_bio_if(
        self: &std::sync::Arc<Self>,
        bio: String,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        self.edit_account_profile_if(None, None, bio, authorize)
            .await
    }

    /// An explicit profile edit may initialize a missing legacy profile using the
    /// host's current account nickname. Existing signed names always win at commit.
    pub async fn save_account_bio_with_initial_name_if(
        self: &std::sync::Arc<Self>,
        initial_display_name: String,
        bio: String,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        self.edit_account_profile_if(None, Some(initial_display_name), bio, authorize)
            .await
    }

    /// Timestamps and proof lists are intentionally absent from the edit API.
    pub async fn save_account_profile_if(
        self: &std::sync::Arc<Self>,
        display_name: String,
        bio: String,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        self.edit_account_profile_if(Some(display_name), None, bio, authorize)
            .await
    }

    async fn edit_account_profile_if(
        self: &std::sync::Arc<Self>,
        display_name: Option<String>,
        initial_display_name: Option<String>,
        bio: String,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        let mut deliveries = Vec::new();
        super::message_actions::commit_control_if(authorize, || {
            let mut store = self.profiles.lock().expect("profiles mutex not poisoned");
            let current_name = store
                .get(&self.account_id())?
                .map(|profile| profile.display_name);
            let name = display_name
                .or(current_name)
                .or(initial_display_name)
                .ok_or_else(|| {
                    NodeError::InvalidInput("account profile is not initialized".into())
                })?;
            let profile = self.save_profile_local(&mut store, name, bio, AvatarUpdate::Preserve)?;
            drop(store);
            for peer in self.profile_fanout_targets() {
                if let Some(conversation) = self.prepare_account_profile_delivery(&peer, &profile) {
                    deliveries.push((peer, conversation));
                }
            }
            Ok(())
        })?;
        self.flush_published_profile(deliveries).await;
        Ok(())
    }

    pub(super) fn receive_account_profile(
        &self,
        profile: &AccountProfile,
    ) -> Result<bool, NodeError> {
        if !profile.verify() {
            return Err(NodeError::InvalidInput("invalid account profile".into()));
        }
        if profile.account_id() == self.account_id()
            && self.account.created_at_ms() != profile.created_at_ms
        {
            return Ok(false);
        }
        let mut store = self.profiles.lock().expect("profiles mutex not poisoned");
        let applied = store.record(profile.clone()).map_err(NodeError::Log)?;
        if applied || store.get(&profile.account_id())?.as_ref() == Some(profile) {
            let projected = self.project_account_profile(&store, profile)?;
            if applied || projected {
                let _ = self.profile_incoming.send(ReceivedProfile {
                    account_id: profile.account_id(),
                    avatar: self.account_profiles.avatar(&profile.account_id())?,
                });
            }
        }
        drop(store);
        if profile.account_id() != self.account_id()
            && let Err(error) = self.publish_public_profile_document(&profile.account_id())
        {
            log::debug!("contact profile publication deferred: {error}");
        }
        Ok(applied)
    }

    pub(super) fn receive_trust_card(&self, card: &TrustCard) -> Result<bool, NodeError> {
        let mut store = self
            .trust_cards
            .lock()
            .expect("legacy cards mutex not poisoned");
        let applied = store.record(card.clone()).map_err(NodeError::Log)?;
        let current = store.get(&card.account_id())?.as_ref() == Some(card);
        let pending = store.projection_revision(&card.account_id())?;
        drop(store);
        if applied || current {
            let mut profiles = self.profiles.lock().expect("profiles mutex not poisoned");
            let projected = self
                .account_profiles
                .receive_trust_card(card)
                .map_err(NodeError::Log)?;
            if card.account_id() == self.account_id() {
                self.update_profile_avatar(
                    &mut profiles,
                    self.account_profiles.avatar(&self.account_id())?,
                )?;
            }
            if let Some(revision) = pending {
                self.trust_cards
                    .lock()
                    .expect("legacy cards mutex")
                    .acknowledge_projection(&card.account_id(), revision)?;
            }
            if applied || projected || pending.is_some() {
                let _ = self.profile_incoming.send(ReceivedProfile {
                    account_id: card.account_id(),
                    avatar: self.account_profiles.avatar(&card.account_id())?,
                });
            }
        }
        // Legacy creation claims and proofs never become new account metadata.
        Ok(applied)
    }

    pub(super) fn receive_legacy_profile(
        &self,
        payload: &ProfilePayload,
    ) -> Result<bool, NodeError> {
        let mut store = self.profiles.lock().expect("profiles mutex not poisoned");
        let applied = self
            .account_profiles
            .receive(payload)
            .map_err(NodeError::Log)?;
        if payload.account_id() == self.account_id() {
            self.update_profile_avatar(
                &mut store,
                self.account_profiles.avatar(&self.account_id())?,
            )?;
        }
        Ok(applied)
    }

    pub(super) fn reconcile_account_profiles_on_open(&self) -> Result<(), NodeError> {
        // Independent current-value sources keep their failed projection bits.
        // Ordinary warm opens find no pending keys and never scan peer payloads.
        {
            let store = self.trust_cards.lock().expect("legacy cards mutex");
            loop {
                let pending = store.pending_projection()?;
                if pending.is_empty() {
                    break;
                }
                for (account, revision) in pending {
                    let card = store.get(&account)?.ok_or_else(|| {
                        LogError::CorruptFile("pending trust card missing".into())
                    })?;
                    self.account_profiles.receive_trust_card(&card)?;
                    store.acknowledge_projection(&account, revision)?;
                }
            }
        }
        let mut store = self.profiles.lock().expect("profiles mutex");
        loop {
            let pending = store.pending_projection()?;
            if pending.is_empty() {
                break;
            }
            for (account, _) in pending {
                let profile = store
                    .get(&account)?
                    .ok_or_else(|| LogError::CorruptFile("pending profile missing".into()))?;
                self.project_account_profile(&store, &profile)?;
            }
        }
        self.update_profile_avatar(
            &mut store,
            self.account_profiles.avatar(&self.account_id())?,
        )?;
        Ok(())
    }

    pub(super) fn update_profile_avatar(
        &self,
        store: &mut IndexedAccountProfileStore,
        avatar: Option<Vec<u8>>,
    ) -> Result<Option<AccountProfile>, NodeError> {
        let Some(mut profile) = store.get(&self.account_id())? else {
            return Ok(None);
        };
        if profile.avatar != avatar {
            let last = profile.revision.max(
                self.account_profiles
                    .current()
                    .map_or(0, |value| value.updated_at),
            );
            profile.revision = last
                .checked_add(1)
                .or_else(|| (profile.revision < last).then_some(last))
                .ok_or_else(|| {
                    NodeError::InvalidInput("account profile revision exhausted".into())
                })?
                .max(super::node::now_millis());
            profile.avatar = avatar;
            profile.resign(&self.account);
            if !store.record(profile.clone()).map_err(NodeError::Log)? {
                return Err(NodeError::InvalidInput(
                    "account profile could not be saved".into(),
                ));
            }
        }
        self.project_account_profile(store, &profile)?;
        Ok(Some(profile))
    }
}

#[cfg(test)]
#[path = "account_profile_io_tests.rs"]
mod tests;
