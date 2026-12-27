//! Account-bound view of two portable choices. Local edits wait for consent.
//! A system default always belongs to the phone, never to another installation.
use super::{MobileError, MobileSession, Result, State};
use mesh_talk_core::{
    node::{AccountPreference, Node, SyncCategory},
    storage::record_log::EncryptedRecordLog,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, uniffi::Enum)]
pub enum AppearanceField {
    Theme,
    Language,
}

impl AppearanceField {
    fn key(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Language => "language",
        }
    }

    fn supported(self, value: &str) -> bool {
        mesh_talk_app::portable_appearance(self.key(), value)
    }
}

#[derive(Debug, PartialEq, uniffi::Record)]
pub struct PhoneAppearance {
    pub theme: Option<String>,
    pub language: Option<String>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Choice {
    value: Option<String>,
    pending: bool,
    applied: Option<(u64, String)>,
}

fn version(row: &AccountPreference) -> (u64, String) {
    (row.revision, row.device_id.clone())
}

impl Choice {
    fn valid(&self, field: AppearanceField) -> bool {
        self.value
            .as_deref()
            .map_or(!self.pending, |value| field.supported(value))
    }

    fn reconcile(&mut self, node: &Node, field: AppearanceField) -> Result<()> {
        let row = node.account_preference(SyncCategory::Appearance, field.key());
        if self.pending {
            // A crash between the Core write and the local acknowledgement
            // must not mint a new revision just to publish the same value.
            let saved = match row {
                Some(current) if current.value == self.value => current,
                _ => node
                    .set_account_preference(
                        SyncCategory::Appearance,
                        field.key().into(),
                        self.value.clone(),
                    )
                    .map_err(|_| MobileError::Profile)?,
            };
            self.applied = Some(version(&saved));
            self.pending = false;
        } else if let Some(row) = row {
            let latest = version(&row);
            if self.applied.as_ref().is_none_or(|old| old < &latest) {
                if row
                    .value
                    .as_deref()
                    .is_none_or(|value| field.supported(value))
                {
                    self.value = row.value;
                }
                self.applied = Some(latest);
            }
        }
        Ok(())
    }
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
struct Snapshot {
    theme: Choice,
    language: Choice,
}

pub(super) struct AppearanceStore {
    file: Option<EncryptedRecordLog<Snapshot>>,
    saved: Snapshot,
}

fn invalid<T>(_: T) -> MobileError {
    MobileError::Profile
}

impl AppearanceStore {
    fn load(path: &Path, password: &str) -> Result<Self> {
        if !path.try_exists().map_err(invalid)? {
            return Ok(Self {
                file: None,
                saved: Snapshot::default(),
            });
        }
        let (file, mut rows) =
            EncryptedRecordLog::<Snapshot>::open(path, password, b"MTLOOK").map_err(invalid)?;
        let saved = rows.pop().unwrap_or_default();
        if !rows.is_empty()
            || !saved.theme.valid(AppearanceField::Theme)
            || !saved.language.valid(AppearanceField::Language)
        {
            return Err(MobileError::Profile);
        }
        Ok(Self {
            file: Some(file),
            saved,
        })
    }

    fn persist(&mut self, path: &Path, password: &str, next: Snapshot) -> Result<()> {
        if self.saved == next {
            return Ok(());
        }
        if self.file.is_none() {
            self.file = Some(
                EncryptedRecordLog::open(path, password, b"MTLOOK")
                    .map_err(invalid)?
                    .0,
            );
        }
        self.file
            .as_mut()
            .ok_or(MobileError::Profile)?
            .rewrite(std::slice::from_ref(&next))
            .map_err(invalid)?;
        self.saved = next;
        Ok(())
    }
}

impl State {
    pub(super) fn preferences(
        &mut self,
        change: Option<(AppearanceField, Option<String>)>,
    ) -> Result<PhoneAppearance> {
        let path = self
            .profile
            .directory
            .join(format!("appearance-{}.log", self.node.account_id()));
        if self.appearance.is_none() {
            self.appearance = Some(AppearanceStore::load(&path, &self.password)?);
        }
        let store = self.appearance.as_mut().ok_or(MobileError::Profile)?;
        if let Some((field, value)) = change {
            let mut next = store.saved.clone();
            let choice = match field {
                AppearanceField::Theme => &mut next.theme,
                AppearanceField::Language => &mut next.language,
            };
            // Following this phone's system setting is a private override.
            // Ignore an already observed shared choice until its next edit.
            choice.applied = self
                .node
                .account_preference(SyncCategory::Appearance, field.key())
                .as_ref()
                .map(version);
            choice.pending = value.is_some();
            choice.value = value;
            store.persist(&path, &self.password, next)?;
        }
        if self.node.device_sync_policy().appearance {
            let mut next = store.saved.clone();
            next.theme.reconcile(&self.node, AppearanceField::Theme)?;
            next.language
                .reconcile(&self.node, AppearanceField::Language)?;
            store.persist(&path, &self.password, next)?;
        }
        Ok(PhoneAppearance {
            theme: store.saved.theme.value.clone(),
            language: store.saved.language.value.clone(),
        })
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn appearance(&self) -> Result<PhoneAppearance> {
        self.access(|s, _| s.preferences(None))
    }

    pub fn set_appearance(
        &self,
        account_id: String,
        field: AppearanceField,
        value: Option<String>,
    ) -> Result<PhoneAppearance> {
        self.access(|s, _| {
            if s.node.account_id() != account_id
                || value.as_deref().is_some_and(|v| !field.supported(v))
            {
                return Err(MobileError::InvalidInput);
            }
            s.preferences(Some((field, value)))
        })
    }
}
