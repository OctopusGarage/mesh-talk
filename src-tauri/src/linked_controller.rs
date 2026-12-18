//! A controller verifies its local user before starting one control request.
//! The host's native input grant never leaves the host.
use crate::{
    app_lock::SensitiveAction, chat_commands::NodeState, commands::CommandError,
    runtime_admission::RuntimeAdmission, settings::SettingsState, state::AppState,
};
use mesh_talk_core::node::NodeRuntime;

type DeviceKeys = ([u8; 32], [u8; 32]);

fn denied() -> CommandError {
    CommandError::Authorization("Linked desktop unavailable".into())
}

fn selected_keys(
    own_id: &str,
    peer: &str,
    enabled: bool,
    mut devices: impl Iterator<Item = (String, DeviceKeys)>,
) -> Result<DeviceKeys, CommandError> {
    if !enabled || peer == own_id {
        return Err(denied());
    }
    devices
        .find(|(id, _)| id == peer)
        .map(|(_, keys)| keys)
        .ok_or_else(denied)
}

pub(crate) fn linked_keys(
    runtime: &NodeRuntime,
    settings: &SettingsState,
    owner: &str,
    peer: &str,
) -> Result<DeviceKeys, CommandError> {
    let prefs = settings.get_for_owner(owner)?;
    selected_keys(
        runtime.user_id(),
        peer,
        prefs.calls_enabled && prefs.optional_features.remote_control,
        runtime.handle().linked_devices().into_iter().map(|d| {
            (
                d.public.user_id(),
                (d.public.ed25519_pub, d.public.x25519_pub),
            )
        }),
    )
}

#[tauri::command]
pub(crate) async fn verify_linked_controller(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    settings: tauri::State<'_, SettingsState>,
    owner: String,
    peer: String,
    password: Option<String>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let check = |runtime: &NodeRuntime| linked_keys(runtime, &settings, &owner, &peer);
    let expected = admission.with_runtime(check).await?;
    let proof = SensitiveAction::verify(
        &app,
        admission.lease(),
        password,
        "control the selected linked PC",
    )
    .await?;
    admission
        .with_runtime(|runtime| {
            if check(runtime)? != expected {
                return Err(denied());
            }
            // Admission already holds the session guard. Only take the revision guard.
            proof.commit(|| Ok(()))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_an_enabled_certified_sibling_and_both_keys() {
        let key = ([1; 32], [2; 32]);
        let devices = || [("local".into(), ([0; 32], [0; 32])), ("remote".into(), key)].into_iter();
        assert!(selected_keys("local", "local", true, devices()).is_err());
        assert!(selected_keys("local", "remote", false, devices()).is_err());
        assert!(selected_keys("local", "unknown", true, devices()).is_err());
        assert_eq!(
            selected_keys("local", "remote", true, devices()).unwrap(),
            key
        );
    }
}
