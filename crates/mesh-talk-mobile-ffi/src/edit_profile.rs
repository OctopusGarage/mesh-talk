//! The signed account profile belongs to Core. The mobile form holds an opaque
//! revision token and never submits timestamps, proof lists or signing keys.
use super::{MobileError, MobileSession, Result, State};
use mesh_talk_core::{
    identity::user::User,
    node::{AccountProfile, MAX_PUBLISHED_AVATAR_BYTES, NodeError},
};

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct MyProfile {
    pub account_id: String,
    pub display_name: String,
    pub bio: String,
    pub avatar: Option<String>,
    pub version: Option<String>,
}

fn read_error<T>(_: T) -> MobileError {
    MobileError::Profile
}

fn version(profile: &AccountProfile) -> String {
    hex::encode(profile.signature)
}

pub(super) fn avatar_url(bytes: Option<Vec<u8>>) -> Option<String> {
    bytes
        .and_then(|data| String::from_utf8(data).ok())
        .filter(|url| mesh_talk_app::valid_avatar_url(url))
}

fn present(profile: AccountProfile) -> MyProfile {
    MyProfile {
        account_id: profile.account_id(),
        version: Some(version(&profile)),
        display_name: profile.display_name,
        bio: profile.bio,
        avatar: avatar_url(profile.avatar),
    }
}

impl State {
    fn edit_profile(&mut self, input: MyProfile) -> Result<MyProfile> {
        if input.account_id != self.node.account_id() {
            return Err(MobileError::Conflict);
        }
        let previous = self
            .node
            .account_profile(&input.account_id)
            .map_err(read_error)?;
        if previous.as_ref().map(version) != input.version {
            return Err(MobileError::Conflict);
        }
        let name =
            User::validate_display_name(&input.display_name).ok_or(MobileError::InvalidInput)?;
        let old_avatar = previous.as_ref().and_then(|old| old.avatar.as_deref());
        let avatar = match input.avatar {
            Some(url) => {
                if !mesh_talk_app::valid_avatar_url(&url)
                    || (url.len() > MAX_PUBLISHED_AVATAR_BYTES
                        && Some(url.as_bytes()) != old_avatar)
                {
                    return Err(MobileError::InvalidInput);
                }
                Some(url.into_bytes())
            }
            // Never erase a legacy photo the editor could not present.
            None => old_avatar
                .filter(|bytes| {
                    !std::str::from_utf8(bytes).is_ok_and(mesh_talk_app::valid_avatar_url)
                })
                .map(<[u8]>::to_vec),
        };
        let saved = self
            .node
            .replace_own_profile_if_current(
                previous.as_ref().map(|value| &value.signature),
                name,
                input.bio,
                avatar,
            )
            .map_err(|err| match err {
                NodeError::InvalidInput(_) => MobileError::InvalidInput,
                _ => MobileError::Profile,
            })?
            .ok_or(MobileError::Conflict)?;
        if self.name != saved.display_name {
            if let Some(lan) = &self.lan {
                lan.set_display_name(&saved.display_name)
                    .map_err(|_| MobileError::Network)?;
            }
            self.name.clone_from(&saved.display_name);
        }
        Ok(present(saved))
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn my_profile(&self) -> Result<MyProfile> {
        self.access(|s, _| {
            let id = s.node.account_id();
            Ok(s.node
                .account_profile(&id)
                .map_err(read_error)?
                .map(present)
                .unwrap_or_else(|| MyProfile {
                    account_id: id,
                    display_name: s.name.clone(),
                    bio: String::new(),
                    avatar: None,
                    version: None,
                }))
        })
    }

    pub fn save_my_profile(&self, profile: MyProfile) -> Result<MyProfile> {
        self.access(|s, _| s.edit_profile(profile))
    }
}
