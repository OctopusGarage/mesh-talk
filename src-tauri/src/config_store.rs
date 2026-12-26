//! JSON helpers for global app settings and account-scoped contact preferences.
//!
//! Contact files live under `accounts/<host owner>/`; legacy global contact files
//! cannot be assigned safely to an account and are archived without attribution.

use crate::{commands::CommandError, state::AppState};
use serde::{Serialize, de::DeserializeOwned};
use std::path::Path;
use std::path::PathBuf;

/// Files belonging to a signed-in host account live beside its node profile.
pub fn account_path(root: &Path, owner: &str, filename: &str) -> Option<PathBuf> {
    if owner.is_empty()
        || owner.len() > 128
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(root.join("accounts").join(owner).join(filename))
}

/// Hold session authority through the whole local read or write. The explicit owner
/// prevents a queued command from being applied to a replacement login.
pub fn with_account<T>(
    app: &AppState,
    owner: &str,
    filename: &str,
    operation: impl FnOnce(&Path) -> Result<T, CommandError>,
) -> Result<T, CommandError> {
    app.session()
        .with_owner(|current| {
            if current != Some(owner) || app.app_lock().is_locked() {
                return Err("account session mismatch or app locked".into());
            }
            let path =
                account_path(&crate::data_dir(), owner, filename).ok_or("invalid account owner")?;
            Ok(operation(&path))
        })
        .map_err(CommandError::Authorization)?
}

/// Preserve the originating generation across asynchronous settings application.
pub(crate) fn with_account_lease<T>(
    app: &AppState,
    lease: &crate::state::SessionLease,
    filename: &str,
    operation: impl FnOnce(&Path) -> Result<T, CommandError>,
) -> Result<T, CommandError> {
    app.session()
        .matching(lease, |_| {
            if app.app_lock().is_locked() {
                return Err(CommandError::Authorization("app locked".into()));
            }
            let path = account_path(&crate::data_dir(), lease.owner(), filename)
                .ok_or_else(|| CommandError::Authorization("invalid account owner".into()))?;
            operation(&path)
        })
        .map_err(CommandError::Authorization)?
}

/// A missing native record is the only condition that permits legacy import.
pub(crate) fn read_optional_json<T: DeserializeOwned>(
    path: &Path,
    max_bytes: u64,
) -> Result<Option<T>, CommandError> {
    read_optional_bytes(path, max_bytes)?
        .map(|bytes| {
            serde_json::from_slice(&bytes).map_err(|error| CommandError::Io(error.to_string()))
        })
        .transpose()
}

fn read_optional_bytes(path: &Path, max_bytes: u64) -> Result<Option<Vec<u8>>, CommandError> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(CommandError::Io(e.to_string())),
    };
    let too_large = || CommandError::InvalidInput("Stored JSON exceeds its size limit".into());
    if file
        .metadata()
        .map_err(|e| CommandError::Io(e.to_string()))?
        .len()
        > max_bytes
    {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| CommandError::Io(e.to_string()))?;
    if bytes.len() as u64 > max_bytes {
        return Err(too_large());
    }
    Ok(Some(bytes))
}

pub fn write_account<T: Serialize>(path: &Path, value: &T) -> Result<(), CommandError> {
    prepare_account_write(path, value)?.commit()
}

/// Serialization and durable staging can run without session authority. Only
/// the atomic replacement needs the caller's exact-session commit guard.
pub(crate) struct PreparedAccountWrite {
    temporary: tempfile::NamedTempFile,
    destination: PathBuf,
}

impl PreparedAccountWrite {
    /// Policy transitions that revoke another recovery source also synchronize
    /// the containing directory before acknowledging the replacement.
    pub(crate) fn commit_durable(self) -> Result<(), CommandError> {
        #[cfg(unix)]
        let directory = std::fs::File::open(
            self.destination
                .parent()
                .ok_or_else(|| CommandError::Io("invalid account path".into()))?,
        )
        .map_err(|e| CommandError::Io(e.to_string()))?;
        self.commit()?;
        #[cfg(unix)]
        directory
            .sync_all()
            .map_err(|e| CommandError::Io(e.to_string()))?;
        Ok(())
    }

    pub(crate) fn commit(self) -> Result<(), CommandError> {
        self.temporary
            .persist(self.destination)
            .map_err(|e| CommandError::Io(e.to_string()))?;
        Ok(())
    }
}

pub(crate) fn prepare_account_write<T: Serialize + ?Sized>(
    path: &Path,
    value: &T,
) -> Result<PreparedAccountWrite, CommandError> {
    use std::io::Write;
    let parent = path
        .parent()
        .ok_or_else(|| CommandError::Io("invalid account path".into()))?;
    std::fs::create_dir_all(parent).map_err(|e| CommandError::Io(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| CommandError::Io(e.to_string()))?;
    }
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|e| CommandError::Io(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| CommandError::Io(e.to_string()))?;
    }
    serde_json::to_writer_pretty(&mut temporary, value)
        .map_err(|e| CommandError::Internal(e.to_string()))?;
    temporary
        .flush()
        .map_err(|e| CommandError::Io(e.to_string()))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|e| CommandError::Io(e.to_string()))?;
    Ok(PreparedAccountWrite {
        temporary,
        destination: path.to_owned(),
    })
}

/// `<app config dir>/<filename>`, or `None` if there is no app config dir.
pub fn config_path<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    filename: &str,
) -> Option<PathBuf> {
    use tauri::Manager;
    if let Some(root) = crate::configured_data_root() {
        return Some(root.join("config").join(filename));
    }
    app.path().app_config_dir().ok().map(|d| d.join(filename))
}

/// Move app-wide contact metadata aside before any account can read it. These
/// files contain no owner, so silently importing them into a login is unsafe.
pub fn quarantine_legacy<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    let Some(path) = config_path(app, "favorites.json") else {
        return;
    };
    if let Some(root) = path.parent()
        && let Err(error) = quarantine_legacy_at(root)
    {
        log::warn!("Could not quarantine legacy contact preferences: {error}");
    }
}

fn quarantine_legacy_at(root: &Path) -> std::io::Result<()> {
    let archive = root.join("legacy-unassigned");
    for filename in ["favorites.json", "trust.json", "avatars.json"] {
        let source = root.join(filename);
        if !source.exists() {
            continue;
        }
        std::fs::create_dir_all(&archive)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&archive, std::fs::Permissions::from_mode(0o700))?;
            std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o600))?;
        }
        let mut destination = archive.join(filename);
        for index in 1..=1000 {
            if !destination.exists() {
                break;
            }
            destination = archive.join(format!("{filename}.{index}"));
        }
        if destination.exists() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "legacy archive full",
            ));
        }
        std::fs::rename(source, destination)?;
    }
    Ok(())
}

/// Preserve the old mixed global settings document before removing its unowned
/// account preferences. The archive is never loaded as an account's settings.
pub(crate) fn archive_legacy_settings_at(source: &Path) -> std::io::Result<bool> {
    let raw = match std::fs::read(source) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let parsed: serde_json::Value = serde_json::from_slice(&raw)?;
    let Some(object) = parsed.as_object() else {
        return Ok(false);
    };
    if !object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "update_channel"
                | "update_mode"
                | "discovery_port"
                | "minimize_to_tray"
                | "stay_signed_in"
                | "startup_verification"
                | "last_user"
        )
    }) {
        return Ok(false);
    }
    let archive = source.parent().unwrap().join("legacy-unassigned");
    std::fs::create_dir_all(&archive)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&archive, std::fs::Permissions::from_mode(0o700))?;
    }
    let mut destination = archive.join("settings.json");
    for index in 1..=1000 {
        if !destination.exists() {
            break;
        }
        destination = archive.join(format!("settings.json.{index}"));
    }
    if destination.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "legacy archive full",
        ));
    }
    std::fs::write(&destination, raw)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(true)
}

/// Only an absent account or installation document represents first use. Existing records must
/// be readable before the host can publish or replace them.
pub fn read_account<T: DeserializeOwned + Default>(path: &Path) -> Result<T, CommandError> {
    read_account_bounded(path, u64::MAX)
}

pub(crate) fn read_account_bounded<T: DeserializeOwned + Default>(
    path: &Path,
    max: u64,
) -> Result<T, CommandError> {
    let Some(raw) = read_optional_bytes(path, max)? else {
        return Ok(T::default());
    };
    // Serde's derived struct visitor also accepts positional arrays. Settings
    // files have always been keyed objects, including older partial documents.
    if raw.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return Err(CommandError::Io("Expected a JSON object".into()));
    }
    serde_json::from_slice(&raw)
        .map_err(|error| CommandError::Io(format!("Could not read stored JSON: {error}")))
}

#[cfg(test)]
mod account_tests {
    use super::*;
    use crate::services::{auth_service::AuthService, user::User};
    use mesh_talk_core::{identity::manager::IdentityManager, storage::file_manager::FileManager};
    use std::sync::Arc;

    #[test]
    fn prepared_account_write_changes_nothing_until_commit_and_cleans_up_on_drop() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("favorites.json");
        write_account(&path, &serde_json::json!({"old": true})).unwrap();
        let staged = prepare_account_write(&path, &serde_json::json!({"new": true})).unwrap();
        assert_eq!(
            read_account::<serde_json::Value>(&path).unwrap(),
            serde_json::json!({"old": true})
        );
        drop(staged);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
        let staged = prepare_account_write(&path, &serde_json::json!({"new": true})).unwrap();
        staged.commit().unwrap();
        assert_eq!(
            read_account::<serde_json::Value>(&path).unwrap(),
            serde_json::json!({"new": true})
        );
    }

    #[test]
    fn contact_preferences_are_isolated_by_host_account() {
        let root = tempfile::tempdir().unwrap();
        let alice = account_path(root.path(), "alice", "favorites.json").unwrap();
        let bob = account_path(root.path(), "bob", "favorites.json").unwrap();
        assert_ne!(alice, bob);
        assert_eq!(alice, root.path().join("accounts/alice/favorites.json"));
        assert_eq!(bob, root.path().join("accounts/bob/favorites.json"));
        assert!(account_path(root.path(), "../alice", "trust.json").is_none());
        assert!(account_path(root.path(), "alice/bob", "avatars.json").is_none());
        write_account(&alice, &serde_json::json!({"contact": "Alice's alias"})).unwrap();
        write_account(&bob, &serde_json::json!({"contact": "Bob's alias"})).unwrap();
        let alice_data: serde_json::Value = read_account(&alice).unwrap();
        let bob_data: serde_json::Value = read_account(&bob).unwrap();
        assert_eq!(alice_data["contact"], "Alice's alias");
        assert_eq!(bob_data["contact"], "Bob's alias");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(alice.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(&alice).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn queued_contact_operation_cannot_follow_a_replacement_login() {
        let root = tempfile::tempdir().unwrap();
        let app = AppState::new(AuthService::new(Arc::new(IdentityManager::new(
            FileManager::new(root.path().to_owned()),
        ))));
        let user = |owner: &str| User {
            user_id: owner.into(),
            account_login_name: None,
            name: owner.into(),
            display_name: owner.into(),
            address: String::new(),
            created_at: 0,
            last_seen: 0,
            is_online: true,
        };
        app.session()
            .set("token".into(), user("alice"), "password".into());
        assert!(with_account(&app, "alice", "trust.json", |_| Ok(())).is_ok());
        app.session()
            .set("token".into(), user("bob"), "password".into());
        assert!(with_account(&app, "alice", "trust.json", |_| Ok(())).is_err());
        assert!(with_account(&app, "bob", "trust.json", |_| Ok(())).is_ok());
    }

    #[test]
    fn unowned_legacy_contact_files_leave_the_global_lookup_location() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("trust.json"), b"private").unwrap();
        quarantine_legacy_at(root.path()).unwrap();
        assert!(!root.path().join("trust.json").exists());
        assert_eq!(
            std::fs::read(root.path().join("legacy-unassigned/trust.json")).unwrap(),
            b"private"
        );
        std::fs::write(root.path().join("trust.json"), b"second").unwrap();
        quarantine_legacy_at(root.path()).unwrap();
        assert_eq!(
            std::fs::read(root.path().join("legacy-unassigned/trust.json.1")).unwrap(),
            b"second"
        );
    }

    #[test]
    fn unowned_legacy_settings_are_preserved_before_global_rewrite() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("settings.json");
        let old = br#"{"minimize_to_tray":true,"download_dir":"/alice/private"}"#;
        std::fs::write(&source, old).unwrap();
        archive_legacy_settings_at(&source).unwrap();
        assert_eq!(
            std::fs::read(root.path().join("legacy-unassigned/settings.json")).unwrap(),
            old
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(root.path().join("legacy-unassigned/settings.json"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
}
