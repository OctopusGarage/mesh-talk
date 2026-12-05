//! Explicit installation choices and private per-device appearance projections.
use crate::{
    chat_commands::NodeState, commands::CommandError, config_store, device_profile::DeviceProfile,
    state::AppState,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

static WRITER: Mutex<()> = Mutex::new(());
type Choices = BTreeMap<String, String>;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Snapshot {
    values: Choices,
    pending: BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    Read,
    Import { values: Choices },
    Edit { key: String, value: String },
    Project { key: String, value: String },
    Acknowledge { key: String, value: String },
}

fn id(value: &str) -> bool {
    (3..=80).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
}

fn valid(key: &str, value: &str, private: bool) -> bool {
    if value.len() > 4096 {
        return false;
    }
    match key {
        "language" => matches!(
            value,
            "en" | "es" | "pt-BR" | "ja" | "ko" | "zh-Hans" | "zh-Hant" | "yue"
        ),
        "theme" => matches!(value, "light" | "dark" | "oled") || (private && id(value)),
        "wallpaper_enabled" => matches!(value, "on" | "off"),
        "pack_wallpaper_ids" if private => {
            serde_json::from_str::<Choices>(value).is_ok_and(|values| {
                values.iter().all(|(pack, wallpaper)| {
                    id(pack)
                        && !wallpaper.is_empty()
                        && wallpaper
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                })
            })
        }
        _ => false,
    }
}

impl Snapshot {
    fn apply(&mut self, op: Operation, private: bool) -> Result<bool, CommandError> {
        let invalid = || CommandError::InvalidInput("Invalid appearance preference".into());
        if !self
            .values
            .iter()
            .all(|(key, value)| valid(key, value, private))
            || !self
                .pending
                .iter()
                .all(|key| private && self.values.contains_key(key))
        {
            return Err(CommandError::Io(
                "Invalid stored appearance preferences".into(),
            ));
        }
        let (key, value, dirty) = match op {
            Operation::Read => return Ok(false),
            Operation::Import { values } => {
                if !values.iter().all(|(k, v)| valid(k, v, private)) {
                    return Err(invalid());
                }
                let old = self.values.len();
                for (k, v) in values {
                    self.values.entry(k).or_insert(v);
                }
                return Ok(old != self.values.len());
            }
            Operation::Edit { key, value } => (key, value, private),
            Operation::Project { key, value } => {
                if self.pending.contains(&key) {
                    return Ok(false);
                }
                (key, value, false)
            }
            Operation::Acknowledge { key, value } => {
                return Ok(self.values.get(&key) == Some(&value) && self.pending.remove(&key));
            }
        };
        if !valid(&key, &value, private) {
            return Err(invalid());
        }
        let added = dirty && self.pending.insert(key.clone());
        let changed = self.values.get(&key) != Some(&value);
        self.values.insert(key, value);
        Ok(added || changed)
    }
}

#[tauri::command]
pub(crate) async fn local_appearance<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    auth: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
    owner: Option<String>,
    account: Option<String>,
    operation: Operation,
) -> Result<Snapshot, CommandError> {
    let profile = match (owner, account) {
        (Some(owner), Some(account)) => {
            Some(DeviceProfile::capture(&auth, &node, &owner, account)?)
        }
        (None, None) => None,
        _ => {
            return Err(CommandError::Authorization(
                "Incomplete appearance scope".into(),
            ));
        }
    };
    let path = match &profile {
        Some(profile) => profile.directory.join("appearance.json"),
        None => config_store::config_path(&app, "appearance.json")
            .ok_or_else(|| CommandError::Io("No settings directory".into()))?,
    };
    tokio::task::spawn_blocking(move || {
        let _writer = WRITER
            .lock()
            .map_err(|_| CommandError::Internal("Appearance writer unavailable".into()))?;
        let mut snapshot: Snapshot = config_store::read_account_bounded(&path, 32 * 1024)?;
        let prepared = snapshot
            .apply(operation, profile.is_some())?
            .then(|| config_store::prepare_account_write(&path, &snapshot))
            .transpose()?;
        let finish = || {
            if let Some(prepared) = prepared {
                prepared.commit_durable()?;
            }
            Ok(snapshot)
        };
        match profile {
            Some(profile) => profile.with_current(finish),
            None => finish(),
        }
    })
    .await
    .map_err(|_| CommandError::Internal("Appearance worker stopped".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_appearance_scopes_keep_private_ids_and_pending_edits_out_of_installation_defaults() {
        let mut install = Snapshot::default();
        let mut profile = Snapshot::default();
        let theme = |v: &str| Operation::Edit {
            key: "theme".into(),
            value: v.into(),
        };
        assert!(install.apply(theme("private.theme"), false).is_err());
        install.apply(theme("light"), false).unwrap();
        install
            .apply(
                Operation::Import {
                    values: Choices::from([("theme".into(), "dark".into())]),
                },
                false,
            )
            .unwrap();
        assert_eq!(install.values["theme"], "light");
        profile.apply(theme("private.theme"), true).unwrap();
        profile
            .apply(
                Operation::Project {
                    key: "theme".into(),
                    value: "oled".into(),
                },
                true,
            )
            .unwrap();
        assert_eq!(profile.values["theme"], "private.theme");
        let path = tempfile::tempdir().unwrap();
        let file = path.path().join("appearance.json");
        config_store::write_account(&file, &profile).unwrap();
        let mut reopened: Snapshot = config_store::read_account(&file).unwrap();
        assert!(reopened.pending.contains("theme"));
        reopened
            .apply(
                Operation::Acknowledge {
                    key: "theme".into(),
                    value: "light".into(),
                },
                true,
            )
            .unwrap();
        assert!(reopened.pending.contains("theme"));
        reopened
            .apply(
                Operation::Acknowledge {
                    key: "theme".into(),
                    value: "private.theme".into(),
                },
                true,
            )
            .unwrap();
        assert!(reopened.pending.is_empty());
    }
}
