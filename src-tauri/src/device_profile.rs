//! Device-only records scoped to the unlocked local user and observed crypto account.
use crate::{
    chat_commands::NodeState,
    commands::CommandError,
    config_store::account_path,
    runtime_admission::RuntimeAdmission,
    state::{AppState, SessionLease},
};
use std::path::PathBuf;

pub(crate) struct DeviceProfile {
    app: AppState,
    node: NodeState,
    lease: SessionLease,
    revision: u64,
    startup_id: String,
    account: String,
    pub(crate) directory: PathBuf,
}

impl DeviceProfile {
    pub(crate) fn capture(
        app: &AppState,
        node: &NodeState,
        owner: &str,
        account: String,
    ) -> Result<Self, CommandError> {
        let admission = RuntimeAdmission::capture(app, node, owner)?;
        let revision = app.app_lock().authorization_revision()?;
        let startup_id = node.with_startup_identity(
            app.session(),
            admission.lease(),
            app.app_lock(),
            revision,
            |identity| {
                identity
                    .and_then(|i| i.device_profile_session(&account))
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        CommandError::Authorization("device profile identity unavailable".into())
                    })
            },
        )?;
        if account.len() != 32
            || !account
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(CommandError::Validation("invalid account ID".into()));
        }
        let directory = account_path(&crate::data_dir(), owner, "device-profiles")
            .ok_or_else(|| CommandError::Validation("invalid owner".into()))?
            .join(&account);
        Ok(Self {
            app: app.clone(),
            node: node.clone(),
            lease: admission.lease().clone(),
            revision,
            startup_id,
            account,
            directory,
        })
    }
    pub(crate) fn with_current<T>(
        &self,
        commit: impl FnOnce() -> Result<T, CommandError>,
    ) -> Result<T, CommandError> {
        self.node.with_startup_identity(
            self.app.session(),
            &self.lease,
            self.app.app_lock(),
            self.revision,
            |identity| {
                if identity.and_then(|i| i.device_profile_session(&self.account))
                    != Some(self.startup_id.as_str())
                {
                    return Err(CommandError::Authorization(
                        "device profile session retired".into(),
                    ));
                }
                commit()
            },
        )
    }
}
