//! Installation-wide admission for independent mobile profiles. Keep the first
//! node at its original path. The additional directories are named by the
//! immutable local user UUID from Core, never by text supplied by the UI.
use super::{MobileError, Result, login::manager};
use mesh_talk_core::{
    identity::{account_login::AccountLoginHint, user::User},
    storage::profile::ProfileStorageLease,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn invalid<T>(_: T) -> MobileError {
    MobileError::Profile
}

fn directory(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(MobileError::Profile),
    }
}

enum Original {
    Missing,
    Legacy,
    Named,
}

fn original(dir: &Path) -> Result<Original> {
    if !directory(dir)? {
        Ok(Original::Missing)
    } else if directory(&dir.join("login"))? {
        Ok(Original::Named)
    } else {
        Ok(Original::Legacy)
    }
}

fn additional(dir: &Path) -> Result<Option<fs::ReadDir>> {
    if directory(dir)? {
        Ok(Some(fs::read_dir(dir).map_err(invalid)?))
    } else {
        Ok(None)
    }
}

#[derive(uniffi::Record)]
pub struct LocalProfiles {
    pub legacy: bool,
    pub named: bool,
}

impl LocalProfiles {
    pub fn inspect(root: &Path) -> Result<Self> {
        let first = original(&root.join("profile"));
        let others = additional(&root.join("profiles")).and_then(|dirs| {
            dirs.into_iter()
                .flatten()
                .next()
                .transpose()
                .map_err(invalid)
        });
        let legacy = matches!(first, Ok(Original::Legacy));
        let named = matches!(first, Ok(Original::Named)) || matches!(others, Ok(Some(_)));
        // A damaged location must never be mistaken for an empty install or
        // a password-only profile. Still offer a healthy neighbor's method.
        if !legacy && !named {
            first?;
            others?;
        }
        Ok(Self { legacy, named })
    }

    pub fn any(&self) -> bool {
        self.named || self.legacy
    }
}

/// Only disclose which forms to offer. Do not read usernames, decrypt profiles
/// or create storage while the app is locked.
#[uniffi::export]
pub fn local_profiles(root: String) -> Result<LocalProfiles> {
    if root.is_empty() {
        return Err(MobileError::InvalidInput);
    }
    super::recovery::discard_interrupted_work(Path::new(&root));
    LocalProfiles::inspect(Path::new(&root))
}

pub(super) struct PhoneStore(ProfileStorageLease);

pub(super) struct LocalProfile {
    pub store: PhoneStore,
    pub directory: PathBuf,
}

impl PhoneStore {
    // Lock order: installation, selected profile, individual short-lived
    // identity operations. The installation and profile leases never wait.
    pub fn acquire(root: &Path) -> Result<Self> {
        ProfileStorageLease::acquire(root)
            .map(Self)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    MobileError::Busy
                } else {
                    MobileError::Profile
                }
            })
    }

    fn root(&self) -> &Path {
        self.0.canonical_root()
    }

    pub fn select(self, directory: PathBuf) -> LocalProfile {
        LocalProfile {
            store: self,
            directory,
        }
    }

    pub fn legacy(root: &Path) -> Result<LocalProfile> {
        if !LocalProfiles::inspect(root)?.legacy {
            return Err(MobileError::Profile);
        }
        let store = Self::acquire(root)?;
        let first = store.root().join("profile");
        if !matches!(original(&first)?, Original::Legacy) {
            return Err(MobileError::Profile);
        }
        Ok(store.select(first))
    }

    fn binding(dir: &Path) -> Result<AccountLoginHint> {
        let login = dir.join("login");
        if !directory(dir)? || !directory(&login)? {
            return Err(MobileError::Profile);
        }
        let mut hints = manager(&login).account_login_hints().map_err(invalid)?;
        if hints.len() != 1 {
            return Err(MobileError::Profile);
        }
        Ok(hints.pop().expect("one validated login"))
    }

    // Stream one public binding per user on sign-in or a namespace change.
    // A broken store cannot take a healthy user's login away. Fail closed on
    // writes if we cannot establish that the new name and account are free.
    fn visit(
        &self,
        mut inspect: impl FnMut(PathBuf, Result<AccountLoginHint>) -> Result<()>,
    ) -> Result<()> {
        let first = self.root().join("profile");
        match original(&first) {
            Ok(Original::Named) => {
                let binding = Self::binding(&first);
                inspect(first, binding)?;
            }
            Ok(Original::Legacy | Original::Missing) => {}
            Err(error) => inspect(first, Err(error))?,
        }
        let others = self.root().join("profiles");
        let entries = match additional(&others) {
            Ok(Some(entries)) => entries,
            Ok(None) => return Ok(()),
            Err(error) => return inspect(others, Err(error)),
        };
        for item in entries {
            let path = item.map_err(invalid)?.path();
            let binding = Self::binding(&path).and_then(|hint| {
                if path.file_name().and_then(|s| s.to_str()) != Some(hint.local_user_id.as_str()) {
                    return Err(MobileError::Profile);
                }
                Ok(hint)
            });
            inspect(path, binding)?;
        }
        Ok(())
    }

    pub fn named(root: &Path, alias: &str) -> Result<(LocalProfile, AccountLoginHint)> {
        if !User::validate_username(alias) || !LocalProfiles::inspect(root)?.named {
            return Err(MobileError::Profile);
        }
        let store = Self::acquire(root)?;
        let mut found = None;
        store.visit(|path, binding| {
            if let Ok(hint) = binding
                && hint.login_name == alias
            {
                if found.is_some() {
                    return Err(MobileError::Profile);
                }
                found = Some((path, hint));
            }
            Ok(())
        })?;
        let (dir, hint) = found.ok_or(MobileError::Profile)?;
        Ok((store.select(dir), hint))
    }

    pub fn available(
        &self,
        owner: Option<&Path>,
        name: Option<&str>,
        account: Option<&str>,
    ) -> Result<()> {
        // An interrupted switch may have committed its account keystore
        // without publishing its destination alias. Reserve the namespace
        // until that user resumes. Other sign-ins remain available.
        let first = self.root().join("profile");
        if owner != Some(first.as_path()) && super::adoption::pending(&first)? {
            return Err(MobileError::Busy);
        }
        self.visit(|path, binding| {
            if Some(path.as_path()) == owner {
                return Ok(());
            }
            if super::adoption::pending(&path)? {
                return Err(MobileError::Busy);
            }
            let hint = binding?;
            if name.is_some_and(|n| n == hint.login_name || n == hint.storage_username)
                || account == Some(hint.account_id.as_str())
            {
                return Err(MobileError::AccountExists);
            }
            Ok(())
        })
    }

    /// Called only for a complete, reopened stage while holding this lease.
    /// Publication itself belongs to the caller's cancellation boundary.
    pub fn destination(&self, stage: &Path) -> Result<PathBuf> {
        let first = self.root().join("profile");
        if !LocalProfiles::inspect(self.root())?.any() {
            return Ok(first);
        }
        let hint = Self::binding(stage)?;
        self.available(None, Some(&hint.login_name), Some(&hint.account_id))?;
        let users = self.root().join("profiles");
        fs::create_dir_all(&users).map_err(invalid)?;
        let target = users.join(hint.local_user_id);
        if directory(&target)? {
            return Err(MobileError::AccountExists);
        }
        Ok(target)
    }
}
