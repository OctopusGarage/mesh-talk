//! Local-only controls remain usable without a reader cache or peer route.
use super::*;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RelayAction {
    List {
        controls: bool,
        after: Option<(String, Option<String>)>,
    },
    Stop {
        grant: String,
        target: Option<String>,
        generation: String,
        forget: bool,
    },
    Trim,
}

#[derive(Serialize)]
pub struct ManagedEntry {
    grant: String,
    target: Option<String>,
    preview: Option<String>,
    relay: bool,
    removed: bool,
    paused: bool,
    participate: bool,
    advertise: bool,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ManagementResult {
    Page {
        generation: String,
        entries: Vec<ManagedEntry>,
        more: bool,
    },
    Saved,
    Trimmed {
        removed: usize,
    },
}

fn manage(
    api: &DiscussionSession<'_>,
    action: RelayAction,
) -> Result<ManagementResult, CommandError> {
    match action {
        RelayAction::List { controls, after } => {
            let cursor = match after {
                None => None,
                Some((grant, id)) => Some((
                    key(&grant)?,
                    id.as_deref().map(key).transpose()?.unwrap_or_default(),
                )),
            };
            let changes = api.subscribe_views();
            let version = api.relay_generation();
            let (rows, more) = api.relay_entries(controls, cursor)?;
            let entries = rows
                .into_iter()
                .map(|r| ManagedEntry {
                    grant: hex::encode(r.grant),
                    target: r.target.map(hex::encode),
                    preview: r.preview,
                    relay: r.relay,
                    removed: r.removed,
                    paused: r.paused,
                    participate: r.participate,
                    advertise: r.advertise,
                })
                .collect();
            if changes.has_changed().unwrap_or(true) || version != api.relay_generation() {
                return Err(closed());
            }
            Ok(ManagementResult::Page {
                generation: version.to_string(),
                entries,
                more,
            })
        }
        RelayAction::Stop {
            grant,
            target,
            generation: version,
            forget,
        } => {
            api.retire_choice(
                key(&grant)?,
                target.as_deref().map(key).transpose()?,
                generation(&version)?,
                forget,
            )
            .map_err(admission_error)?;
            Ok(ManagementResult::Saved)
        }
        RelayAction::Trim => Ok(ManagementResult::Trimmed {
            removed: api.trim_selective_cache()?,
        }),
    }
}

#[tauri::command]
pub async fn nearby_relays(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    action: RelayAction,
) -> Result<ManagementResult, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?;
    let lifetime = ViewLifetime::capture(&app, &admission, &view)?;
    admission
        .blocking(move |runtime, _| {
            lifetime.ensure_current()?;
            let node = runtime.handle();
            let api = lifetime.bind(node.discussion_session().ok_or_else(closed)?);
            let result = manage(&api, action)?;
            lifetime.ensure_current()?;
            Ok(result)
        })
        .await
}
