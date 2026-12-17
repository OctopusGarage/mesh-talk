//! Owns avatar persistence, signed publication and coordinated account transitions.
//! Callers authenticate device/account bindings and authorize local edits; this
//! module owns revision allocation and serializes received profiles with edits.
use super::{
    NodeError,
    profile::{MAX_PUBLISHED_AVATAR_BYTES, ProfilePayload},
    profile_store::IndexedProfileStore,
};
use crate::{eventlog::LogError, identity::account::Account};
use std::sync::{Mutex, MutexGuard};

pub(super) struct AccountProfiles {
    account: Account,
    state: Mutex<State>,
    changes: tokio::sync::watch::Sender<()>,
}
struct State {
    avatars: IndexedProfileStore,
    current: Option<ProfilePayload>,
}
type PhoneAvatar = (String, Option<Vec<u8>>);

impl AccountProfiles {
    pub fn new(account: &Account, avatars: IndexedProfileStore) -> Result<Self, LogError> {
        let current = Self::reconstruct(account, &avatars)?;
        Ok(Self {
            account: Account::from_secret_bytes(account.secret_bytes()),
            state: Mutex::new(State { avatars, current }),
            changes: tokio::sync::watch::channel(()).0,
        })
    }
    fn reconstruct(
        account: &Account,
        avatars: &IndexedProfileStore,
    ) -> Result<Option<ProfilePayload>, LogError> {
        let Some(revision) = avatars.updated_at(&account.account_id())? else {
            return Ok(None);
        };
        Ok(Some(ProfilePayload::new(
            account,
            avatars.avatar(&account.account_id())?,
            revision,
        )))
    }
    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("account profile mutex not poisoned")
    }
    #[cfg(test)]
    pub(super) fn fail_appends_for_test(&self, enabled: bool) {
        self.state().avatars.fail_appends_for_test(enabled);
    }
    pub fn current(&self) -> Option<ProfilePayload> {
        self.state().current.clone()
    }
    pub(super) fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.changes.subscribe()
    }
    pub(super) fn current_revision(&self) -> Option<u64> {
        self.state()
            .current
            .as_ref()
            .map(|profile| profile.updated_at)
    }
    pub(super) fn phone_avatar(
        &self,
        account: &str,
        known: Option<&str>,
    ) -> Result<Option<PhoneAvatar>, LogError> {
        let state = self.state();
        let Some(version) = state.avatars.updated_at(account)? else {
            return Ok(None);
        };
        let revision = version.to_string();
        if known == Some(&revision) {
            return Ok(None);
        }
        Ok(Some((revision, state.avatars.avatar(account)?)))
    }
    pub fn avatar(&self, account: &str) -> Result<Option<Vec<u8>>, LogError> {
        self.state().avatars.avatar(account)
    }
    pub fn selected(&self, account: &str) -> Result<Option<super::ReceivedProfile>, LogError> {
        Ok(self
            .state()
            .avatars
            .selected(account)?
            .map(|entry| super::ReceivedProfile {
                account_id: entry.account_id,
                avatar: entry.avatar,
            }))
    }
    pub(super) fn page(
        &self,
        revision: Option<u64>,
        after: Option<&str>,
    ) -> Result<super::profile_store::AvatarPage, LogError> {
        let state = self.state();
        state
            .avatars
            .page(if revision == Some(state.avatars.revision()?) {
                after
            } else {
                None
            })
    }
    pub(super) fn revision(&self) -> Result<u64, LogError> {
        self.state().avatars.revision()
    }
    /// An identical avatar is a no-op, including an existing clear tombstone.
    pub fn set_avatar(&self, avatar: Option<Vec<u8>>) -> Result<Option<ProfilePayload>, NodeError> {
        if let Some(bytes) = &avatar
            && bytes.len() > MAX_PUBLISHED_AVATAR_BYTES
        {
            return Err(NodeError::Channel(format!(
                "avatar too large: {} bytes (max {MAX_PUBLISHED_AVATAR_BYTES})",
                bytes.len()
            )));
        }
        let mut state = self.state();
        if state
            .current
            .as_ref()
            .is_some_and(|current| current.avatar == avatar)
        {
            return Ok(None);
        }
        let account = self.account.account_id();
        let revision = self.next_avatar_revision(&state)?;
        let payload = ProfilePayload::new(&self.account, avatar.clone(), revision);
        let applied = state
            .avatars
            .record(&account, revision, avatar)
            .map_err(NodeError::Log)?;
        if !applied {
            return Err(NodeError::InvalidInput(
                "avatar update did not advance the durable profile revision".into(),
            ));
        }
        state.current = Some(payload.clone());
        self.changes.send_replace(());
        Ok(Some(payload))
    }
    fn next_avatar_revision(&self, state: &State) -> Result<u64, NodeError> {
        let next = state
            .avatars
            .updated_at(&self.account.account_id())?
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| NodeError::InvalidInput("account profile revision exhausted".into()))?;
        Ok(super::node::now_millis().max(next))
    }
    /// Recheck signatures after caller authentication. Retired metadata is ignored
    /// when reconstructing our own publication, including older MTPF2 profiles.
    pub fn receive(&self, payload: &ProfilePayload) -> Result<bool, LogError> {
        if !payload.verify() {
            return Ok(false);
        }
        let mut state = self.state();
        let account = payload.account_id();
        let applied = state
            .avatars
            .record(&account, payload.updated_at, payload.avatar.clone())?;
        if account == self.account.account_id() {
            let previous = state.current.as_ref().map(|value| value.updated_at);
            state.current = Self::reconstruct(&self.account, &state.avatars)?;
            if state.current.as_ref().map(|value| value.updated_at) != previous {
                self.changes.send_replace(());
            }
        }
        Ok(applied)
    }
    pub fn receive_trust_card(&self, card: &super::TrustCard) -> Result<bool, LogError> {
        if !card.verify() {
            return Ok(false);
        }
        let mut state = self.state();
        let account = card.account_id();
        let applied = state
            .avatars
            .record(&account, card.revision, card.avatar.clone())?;
        if account == self.account.account_id() {
            let previous = state.current.as_ref().map(|value| value.updated_at);
            state.current = Self::reconstruct(&self.account, &state.avatars)?;
            if state.current.as_ref().map(|value| value.updated_at) != previous {
                self.changes.send_replace(());
            }
        }
        Ok(applied)
    }
    pub fn receive_account_profile(
        &self,
        profile: &super::AccountProfile,
    ) -> Result<bool, LogError> {
        if !profile.verify() {
            return Ok(false);
        }
        let mut state = self.state();
        let account = profile.account_id();
        let applied = state
            .avatars
            .record(&account, profile.revision, profile.avatar.clone())?;
        if account == self.account.account_id() {
            let previous = state.current.as_ref().map(|value| value.updated_at);
            state.current = Self::reconstruct(&self.account, &state.avatars)?;
            if state.current.as_ref().map(|value| value.updated_at) != previous {
                self.changes.send_replace(());
            }
        }
        Ok(applied)
    }
    pub fn visit(
        &self,
        visit: impl FnMut(String, u64, Option<Vec<u8>>) -> Result<(), LogError>,
    ) -> Result<(), LogError> {
        self.state().avatars.visit(visit)
    }
    /// Trusted snapshot installation preserves revisions and clear tombstones;
    /// reopening reconstructs publication after installation completes.
    pub fn restore_avatar(
        &self,
        account: &str,
        revision: u64,
        avatar: Option<Vec<u8>>,
    ) -> Result<bool, LogError> {
        self.state().avatars.record(account, revision, avatar)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn open(dir: &std::path::Path, account: &Account) -> AccountProfiles {
        std::fs::create_dir_all(dir).unwrap();
        let identity =
            crate::identity::keystore::load_or_create(&dir.join("identity.keystore"), "pw")
                .unwrap();
        let profile = crate::storage::profile::context::ProfileStorage::open_participant(
            crate::storage::profile::ProfileStorageLease::acquire(dir).unwrap(),
            &identity.public(),
            &account.public(),
            &dir.join("messages.log"),
            &dir.join("sent.log"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        AccountProfiles::new(
            account,
            IndexedProfileStore::from_profile(profile, &dir.join("profiles.log"), "pw").unwrap(),
        )
        .unwrap()
    }
    #[test]
    fn local_edits_and_clear_survive_restart_without_retired_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let profiles = open(dir.path(), &account);
        let first = profiles
            .set_avatar(Some(b"avatar".to_vec()))
            .unwrap()
            .unwrap();
        assert!(first.verify());
        assert!(profiles.set_avatar(first.avatar.clone()).unwrap().is_none());
        let clear = profiles.set_avatar(None).unwrap().unwrap();
        assert!(clear.updated_at > first.updated_at);
        drop(profiles);
        let reopened = open(dir.path(), &account);
        assert_eq!(reopened.current(), Some(clear));
        let page = reopened.page(None, None).unwrap();
        assert_eq!(page.rows, vec![(account.account_id(), None)]);
    }
    #[test]
    fn older_signed_metadata_does_not_return_in_own_publication() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let profiles = open(dir.path(), &account);
        let old = ProfilePayload::new_with_language(
            &account,
            Some(b"sibling".to_vec()),
            100,
            Some("en".into()),
        );
        assert!(profiles.receive(&old).unwrap());
        let current = profiles.current().unwrap();
        assert_eq!(current.avatar, old.avatar);
        assert!(current.verify());
        assert!(!current.language_supported);
        assert!(current.language.is_none());
        let clear = profiles.set_avatar(None).unwrap().unwrap();
        assert!(clear.updated_at > old.updated_at);
        assert!(!clear.language_supported);
    }
    #[test]
    fn invalid_and_stale_profiles_cannot_replace_a_newer_avatar() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let profiles = open(dir.path(), &account);
        let newest = ProfilePayload::new(&account, Some(b"new".to_vec()), 100);
        assert!(profiles.receive(&newest).unwrap());
        let stale = ProfilePayload::new(&account, None, 99);
        assert!(!profiles.receive(&stale).unwrap());
        let mut tampered = ProfilePayload::new(&account, None, 101);
        tampered.avatar = Some(b"forged".to_vec());
        assert!(!profiles.receive(&tampered).unwrap());
        assert_eq!(profiles.current(), Some(newest));
        let id = account.account_id();
        assert_eq!(profiles.phone_avatar(&id, Some("100")).unwrap(), None);
        assert_eq!(
            profiles.phone_avatar(&id, Some("99")).unwrap(),
            Some(("100".into(), Some(b"new".to_vec())))
        );
        assert!(
            profiles
                .receive(&ProfilePayload::new(&account, None, 102))
                .unwrap()
        );
        assert_eq!(
            profiles.phone_avatar(&id, Some("100")).unwrap(),
            Some(("102".into(), None))
        );
    }
    #[test]
    fn restoring_a_clear_preserves_its_revision_on_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let profiles = open(dir.path(), &account);
        profiles
            .restore_avatar(&account.account_id(), 50, None)
            .unwrap();
        drop(profiles);
        let reopened = open(dir.path(), &account);
        let current = reopened.current().unwrap();
        assert_eq!(current.updated_at, 50);
        assert_eq!(current.avatar, None);
        assert!(current.verify());
    }
    #[test]
    fn equal_signed_revisions_converge_after_opposite_delivery_orders() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let avatar = ProfilePayload::new(&account, Some(b"photo".to_vec()), 100);
        let clear = ProfilePayload::new(&account, None, 100);
        let left = open(&dir.path().join("left"), &account);
        let right = open(&dir.path().join("right"), &account);
        left.receive(&avatar).unwrap();
        left.receive(&clear).unwrap();
        right.receive(&clear).unwrap();
        right.receive(&avatar).unwrap();
        assert_eq!(left.current(), right.current());
        assert_eq!(left.current().unwrap().avatar, None);
        drop(left);
        drop(right);
        assert_eq!(
            open(&dir.path().join("left"), &account).current(),
            open(&dir.path().join("right"), &account).current()
        );
    }

    #[test]
    fn exhausted_profile_revision_rejects_edits_without_changing_current_or_disk() {
        for avatar in [Some(b"sibling".to_vec()), None] {
            let dir = tempfile::tempdir().unwrap();
            let account = Account::generate();
            let profiles = open(dir.path(), &account);
            let exhausted = ProfilePayload::new(&account, avatar.clone(), u64::MAX);
            assert!(profiles.receive(&exhausted).unwrap());
            assert!(profiles.set_avatar(avatar.clone()).unwrap().is_none());
            let path = dir.path().join("profiles.log");
            let before = std::fs::read(&path).unwrap();
            let changed = if avatar.is_some() {
                None
            } else {
                Some(b"edit".to_vec())
            };
            assert!(
                profiles.set_avatar(changed).is_err(),
                "a tied revision cannot be acknowledged as a saved edit"
            );
            assert_eq!(profiles.current(), Some(exhausted.clone()));
            assert_eq!(profiles.avatar(&account.account_id()).unwrap(), avatar);
            assert_eq!(std::fs::read(&path).unwrap(), before);
            drop(profiles);
            assert_eq!(open(dir.path(), &account).current(), Some(exhausted));
        }
    }

    #[test]
    fn last_profile_revision_is_saved_once_then_further_edits_fail() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let profiles = open(dir.path(), &account);
        assert!(
            profiles
                .receive(&ProfilePayload::new(
                    &account,
                    Some(b"prior".to_vec()),
                    u64::MAX - 1
                ))
                .unwrap()
        );
        let clear = profiles.set_avatar(None).unwrap().unwrap();
        assert_eq!(clear.updated_at, u64::MAX);
        assert!(clear.avatar.is_none());
        assert!(profiles.set_avatar(Some(b"next".to_vec())).is_err());
        assert_eq!(profiles.current(), Some(clear.clone()));
        drop(profiles);
        assert_eq!(open(dir.path(), &account).current(), Some(clear));
    }
}
