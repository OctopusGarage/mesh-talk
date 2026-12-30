//! One serial command owner per installed participant. Desktop commands never
//! carry process paths, control URLs, login URLs or raw identity proofs.
mod profile;
mod service;
pub(crate) use service::check_package;

use crate::{
    app_lock::AppLock,
    chat_commands::{NodeState, RuntimeAuthority},
    commands::CommandError as Error,
    runtime_admission::RuntimeAdmission,
    state::AppState,
};
use mesh_talk_core::node::{Node, NodeRuntime};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};

type Result<T> = std::result::Result<T, Error>;
fn helper_hash() -> Option<&'static str> {
    // Go's LC_BUILD_VERSION applies to the child, not the desktop app.
    #[cfg(target_os = "macos")]
    if !objc2::available!(macos = 13.0) {
        return None;
    }
    option_env!("MESH_TALK_TSNET_SHA256")
}

fn failed() -> Error {
    Error::Internal("Embedded Tailscale unavailable".into())
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Status,
    Connect,
    Login,
    Disconnect,
    Logout,
    Probe {
        scope: String,
        peer: String,
        device: String,
    },
    Bind {
        scope: String,
        peer: String,
        device: String,
        fingerprint: String,
    },
    Unbind {
        peer: String,
    },
}

#[derive(Serialize, Default)]
pub(crate) struct View {
    state: String,
    enabled: bool,
    account: Option<String>,
    enrolled: bool,
    network: Option<mesh_talk_core::node::TailscaleStatus>,
    scope: String,
    mismatch: bool,
    contacts: Vec<Contact>,
    bindings: Vec<Binding>,
}
#[derive(Serialize)]
struct Contact {
    device: String,
    name: String,
    fingerprint: String,
}
#[derive(Serialize)]
struct Binding {
    peer: String,
    device: String,
    active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<mesh_talk_core::node::TailscalePathProbe>,
}

struct Request {
    action: Action,
    revision: u64,
    reply: oneshot::Sender<Result<View>>,
}
pub(crate) struct Handle {
    node: Weak<Node>,
    sender: mpsc::Sender<Request>,
}

#[derive(Clone, Default)]
pub(crate) struct Slot(Arc<Mutex<Option<Handle>>>);
impl Slot {
    pub fn install(&self, handle: Option<Handle>) {
        *self.0.lock().expect("embedded network slot") = handle;
    }
}

#[tauri::command]
pub(crate) async fn embedded_tailscale(
    state: tauri::State<'_, AppState>,
    nodes: tauri::State<'_, NodeState>,
    owner: String,
    action: Action,
) -> Result<View> {
    let admission = RuntimeAdmission::capture(&state, &nodes, &owner)?;
    let revision = state.app_lock().authorization_revision()?;
    let (reply, result) = oneshot::channel();
    let handle = admission
        .with_runtime(|rt| {
            let slot = state.tailscale.0.lock().map_err(|_| failed())?;
            let Some(handle) = slot.as_ref() else {
                return Ok(None);
            };
            if !handle.node.ptr_eq(&Arc::downgrade(&rt.handle())) {
                return Err(failed());
            }
            handle
                .sender
                .try_send(Request {
                    action,
                    revision,
                    reply,
                })
                .map_err(|_| failed())?;
            Ok(Some(handle.node.clone()))
        })
        .await?;
    let Some(node) = handle else {
        return Ok(View {
            state: "Unavailable".into(),
            ..Default::default()
        });
    };
    let view = result.await.map_err(|_| failed())??;
    admission
        .with_runtime(|rt| {
            if !node.ptr_eq(&Arc::downgrade(&rt.handle()))
                || revision != state.app_lock().authorization_revision()?
            {
                return Err(failed());
            }
            Ok(view)
        })
        .await
}

struct Authority {
    runtime: RuntimeAuthority,
    lock: AppLock,
}
impl Authority {
    fn check<T>(&self, revision: u64, op: impl FnOnce() -> Result<T>) -> Result<T> {
        self.runtime
            .current(|_| self.lock.with_unchanged_revision(revision, op))
            .map_err(|_| failed())?
    }
}

pub(crate) fn attach(
    runtime: &mut NodeRuntime,
    root: &Path,
    authority: &RuntimeAuthority,
    lock: &AppLock,
    installation: watch::Receiver<bool>,
) -> Option<Handle> {
    let hash = helper_hash()?;
    let file = profile::path(
        root,
        authority.lease.owner(),
        runtime.account_id(),
        runtime.user_id(),
    )?;
    let node = runtime.handle();
    let (sender, mut queue) = mpsc::channel::<Request>(2);
    let handle = Handle {
        node: Arc::downgrade(&node),
        sender,
    };
    let auth = Authority {
        runtime: authority.clone(),
        lock: lock.clone(),
    };
    let (shutdown, stopping) = oneshot::channel();
    let task = crate::runtime_bootstrap::publication::graceful_after_install(
        installation,
        stopping,
        move |mut stopping| async move {
            let mut service = service::Service::new(file, node, auth, hash);
            tokio::select! {
                biased;
                _ = &mut stopping => {},
                _ = service.run(&mut queue) => {},
            }
            let _ = tokio::time::timeout(Duration::from_secs(5), service.stop(false)).await;
        },
    );
    runtime.register_graceful_host_task(shutdown, tokio::spawn(task));
    Some(handle)
}
