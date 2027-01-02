//! Persistent policy is a local keychain item. No password, live grant or
//! frame is persisted. Each new visit needs a new observer and capability.
use super::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[repr(C)]
pub(super) struct Panel {
    id: u32,
    pub x: i32,
    pub y: i32,
    w: u32,
    h: u32,
    identity: [u8; 16],
}
impl Panel {
    pub fn geometry(self) -> u64 {
        (u64::from(self.w) << 16) | u64::from(self.h)
    }
}
unsafe extern "C" {
    fn mesh_panels(out: *mut Panel) -> i32;
    #[cfg(target_os = "macos")]
    fn mesh_panel_jpeg(id: u32, out: *mut u8, capacity: usize) -> usize;
}
fn panels() -> Result<Vec<Panel>, CommandError> {
    let mut out = [Panel::default(); 8];
    // SAFETY: both adapters write at most eight repr(C) records.
    let n = unsafe { mesh_panels(out.as_mut_ptr()) };
    if !(1..=8).contains(&n) {
        return Err(denied());
    }
    let mut list = out[..n as usize].to_vec();
    list.sort_by_key(|p| (p.x != 0 || p.y != 0, p.x, p.y, p.id));
    if list
        .iter()
        .any(|p| !(2..=16384).contains(&p.w) || !(2..=16384).contains(&p.h))
    {
        return Err(denied());
    }
    Ok(list)
}
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
struct Policy {
    owner: String,
    account: String,
    host: String,
    peer: String,
    keys: ([u8; 32], [u8; 32]),
    screens: Vec<Panel>,
    minutes: u16,
}
#[derive(Serialize)]
pub(crate) struct Saved {
    available: bool,
    peer: String,
    count: usize,
    minutes: u16,
}
impl Policy {
    // OS display numbers can be reassigned on restart. Match the stable
    // identity and geometry of every approved panel before using a live ID.
    fn select(&self, live: &[Panel], index: usize) -> Result<Panel, CommandError> {
        if live.len() != self.screens.len()
            || !live
                .iter()
                .zip(&self.screens)
                .all(|(now, old)| Panel { id: old.id, ..*now } == *old)
        {
            return Err(denied());
        }
        live.get(index).copied().ok_or_else(denied)
    }
    fn matches(
        &self,
        rt: &mesh_talk_core::node::NodeRuntime,
        settings: &SettingsState,
        owner: &str,
    ) -> Result<(), CommandError> {
        if self.owner != owner
            || self.account != rt.account_id()
            || self.host != rt.user_id()
            || crate::linked_controller::linked_keys(rt, settings, owner, &self.peer)? != self.keys
        {
            return Err(denied());
        }
        Ok(())
    }
    fn summary(&self, available: bool) -> Saved {
        Saved {
            available,
            peer: self.peer.clone(),
            count: self.screens.len(),
            minutes: self.minutes,
        }
    }
}
static VERSION: AtomicU64 = AtomicU64::new(1);
static STORE: Mutex<()> = Mutex::new(());
enum Operation {
    Read,
    Forget,
    Save(Box<Policy>),
}
async fn storage(
    owner: String,
    op: Operation,
    version: u64,
) -> Result<Option<Policy>, CommandError> {
    tokio::task::spawn_blocking(move || {
        let _guard = STORE.lock().map_err(|_| denied())?;
        if VERSION.load(Ordering::SeqCst) != version {
            return Err(denied());
        }
        let entry = keyring::Entry::new("mesh-talk.unattended.v1", &owner).map_err(|_| denied())?;
        match op {
            Operation::Read => match entry.get_secret() {
                Ok(value) => serde_json::from_slice(&value)
                    .map(Some)
                    .map_err(|_| denied()),
                Err(keyring::Error::NoEntry) => Ok(None),
                _ => Err(denied()),
            },
            Operation::Forget => match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(None),
                _ => Err(denied()),
            },
            Operation::Save(policy) => {
                let value = serde_json::to_vec(&*policy).map_err(|_| denied())?;
                entry.set_secret(&value).map_err(|_| denied())?;
                Ok(Some(*policy))
            }
        }
    })
    .await
    .map_err(|_| denied())?
}
#[tauri::command]
pub(crate) async fn saved_desktop(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    settings: tauri::State<'_, SettingsState>,
    forget: bool,
) -> Result<Option<Saved>, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    if forget {
        let version = VERSION.fetch_add(1, Ordering::SeqCst) + 1;
        let generation = GRANT
            .lock()
            .map_err(|_| denied())?
            .as_ref()
            .filter(|g| g.scope.owner == owner)
            .and_then(|g| g.panel.map(|p| p.generation));
        if let Some(id) = generation {
            retire_capture(id, true)
        }
        storage(owner, Operation::Forget, version).await?;
        return Ok(None);
    }
    let saved = storage(
        owner.clone(),
        Operation::Read,
        VERSION.load(Ordering::SeqCst),
    )
    .await?;
    let available = saved
        .as_ref()
        .is_some_and(|p| panels().and_then(|list| p.select(&list, 0)).is_ok());
    admission
        .with_runtime(|rt| {
            Ok(saved.map(|p| p.summary(available && p.matches(rt, &settings, &owner).is_ok())))
        })
        .await
}

#[tauri::command]
pub(crate) async fn remember_desktop(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    settings: tauri::State<'_, SettingsState>,
    owner: String,
    peer: String,
    minutes: u16,
    password: Option<String>,
) -> Result<Saved, CommandError> {
    let version = VERSION.load(Ordering::SeqCst);
    AccessLimits::parse(Some(0), Some(minutes))?;
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let revision = app.app_lock().authorization_revision()?;
    let screens = panels()?;
    let policy = admission
        .with_runtime(|rt| {
            Ok(Policy {
                owner: owner.clone(),
                account: rt.account_id().into(),
                host: rt.user_id().into(),
                keys: crate::linked_controller::linked_keys(rt, &settings, &owner, &peer)?,
                peer,
                screens,
                minutes,
            })
        })
        .await?;
    let proof=crate::app_lock::SensitiveAction::verify(&app,admission.lease(),password,"allow this linked computer to view and control all current displays after restart until revoked").await?;
    if panels()? != policy.screens {
        return Err(denied());
    }
    admission
        .with_runtime(|rt| {
            policy.matches(rt, &settings, &owner)?;
            proof.commit_at_revision(revision, || Ok(()))
        })
        .await?;
    let saved = policy.summary(true);
    storage(
        owner.clone(),
        Operation::Save(Box::new(policy.clone())),
        version,
    )
    .await?;
    if admission
        .with_runtime(|rt| {
            app.app_lock()
                .with_unchanged_revision(revision, || policy.matches(rt, &settings, &owner))
        })
        .await
        .is_err()
    {
        storage(owner, Operation::Forget, version).await?;
        return Err(denied());
    }
    Ok(saved)
}

#[derive(Clone, Copy)]
pub(super) struct Selected {
    pub screen: Panel,
    pub generation: u32,
    pub version: u64,
}
#[derive(Serialize)]
pub(crate) struct Opened {
    token: String,
    width: u32,
    height: u32,
    count: usize,
}
#[tauri::command]
pub(crate) async fn open_desktop(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    settings: tauri::State<'_, SettingsState>,
    owner: String,
    peer: String,
    generation: u32,
    index: usize,
) -> Result<Opened, CommandError> {
    let version = VERSION.load(Ordering::SeqCst);
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let revision = app.app_lock().authorization_revision()?;
    let policy = storage(owner.clone(), Operation::Read, version)
        .await?
        .ok_or_else(denied)?;
    if policy.peer != peer {
        return Err(denied());
    }
    let screen = policy.select(&panels()?, index)?;
    let limits = AccessLimits::parse(Some(0), Some(policy.minutes))?;
    let token = hex::encode(rand::random::<[u8; 32]>());
    admission
        .with_runtime(|rt| {
            policy.matches(rt, &settings, &owner)?;
            app.app_lock().with_unchanged_revision(revision, || {
                let capture = CAPTURE.lock().map_err(|_| denied())?;
                let c = capture
                    .as_ref()
                    .filter(|c| c.generation == generation)
                    .ok_or_else(denied)?;
                let mut grant = GRANT.lock().map_err(|_| denied())?;
                if grant.is_some() || VERSION.load(Ordering::SeqCst) != version {
                    return Err(denied());
                }
                *grant = Some(Grant {
                    scope: InputGrantScope {
                        token: token.clone(),
                        owner: owner.clone(),
                        peer,
                    },
                    keys: policy.keys,
                    revision,
                    admission: admission.clone(),
                    started: c.started,
                    limits,
                    display: screen.geometry(),
                    panel: Some(Selected {
                        screen,
                        generation,
                        version,
                    }),
                    visits: Visits {
                        limit: Some(limits.visit),
                        ..Default::default()
                    },
                });
                Ok(Opened {
                    token,
                    width: screen.w,
                    height: screen.h,
                    count: policy.screens.len(),
                })
            })
        })
        .await
}
pub(super) fn valid(panel: Selected) -> bool {
    panel.version == VERSION.load(Ordering::SeqCst)
        && panels().is_ok_and(|list| list.contains(&panel.screen))
}
#[cfg(target_os = "macos")]
fn frame(panel: Panel) -> Result<Vec<u8>, CommandError> {
    let mut bytes = Vec::<u8>::with_capacity(4 * 1024 * 1024);
    // SAFETY: the synchronous adapter copies at most capacity bytes before return.
    let n = unsafe { mesh_panel_jpeg(panel.id, bytes.as_mut_ptr(), bytes.capacity()) };
    if n == 0 || n > bytes.capacity() {
        return Err(denied());
    }
    unsafe { bytes.set_len(n) };
    Ok(bytes)
}
#[cfg(windows)]
fn frame(panel: Panel) -> Result<Vec<u8>, CommandError> {
    let monitor = xcap::Monitor::all()
        .map_err(|_| denied())?
        .into_iter()
        .find(|m| {
            m.x().ok() == Some(panel.x)
                && m.y().ok() == Some(panel.y)
                && m.width().ok() == Some(panel.w)
                && m.height().ok() == Some(panel.h)
        })
        .ok_or_else(denied)?;
    let pixels = monitor.capture_image().map_err(|_| denied())?;
    let mut output = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(pixels)
        .thumbnail(1920, 1920)
        .write_to(&mut output, image::ImageFormat::Png)
        .map_err(|_| denied())?;
    Ok(output.into_inner())
}
#[tauri::command]
pub(crate) async fn desktop_frame(
    app: tauri::State<'_, AppState>,
    settings: tauri::State<'_, SettingsState>,
    token: String,
) -> Result<tauri::ipc::Response, CommandError> {
    static ONE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = ONE.try_acquire().map_err(|_| denied())?;
    let (admission, revision, panel, owner, peer, keys) = {
        let slot = GRANT.lock().map_err(|_| denied())?;
        let g = slot
            .as_ref()
            .filter(|g| g.scope.token == token)
            .ok_or_else(denied)?;
        (
            g.admission.clone(),
            g.revision,
            g.panel.ok_or_else(denied)?,
            g.scope.owner.clone(),
            g.scope.peer.clone(),
            g.keys,
        )
    };
    let check = |rt: &mesh_talk_core::node::NodeRuntime| {
        if crate::linked_controller::linked_keys(rt, &settings, &owner, &peer)? != keys {
            return Err(denied());
        }
        app.app_lock().with_unchanged_revision(revision, || {
            let slot = GRANT.lock().map_err(|_| denied())?;
            if slot
                .as_ref()
                .is_none_or(|g| !g.scope.matches(&token, &peer, &owner))
                || panel.version != VERSION.load(Ordering::SeqCst)
            {
                return Err(denied());
            }
            Ok(())
        })
    };
    admission.with_runtime(check).await?;
    let bytes = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if !valid(panel) {
            return Err(denied());
        }
        let bytes = frame(panel.screen)?;
        if !valid(panel) {
            return Err(denied());
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| denied())??;
    admission.with_runtime(check).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persisted_displays_resolve_only_exact_topology() {
        let first = Panel {
            id: 1,
            w: 1920,
            h: 1080,
            identity: [1; 16],
            ..Default::default()
        };
        let other = Panel {
            id: 2,
            x: -1920,
            identity: [2; 16],
            ..first
        };
        let p = Policy {
            owner: "local".into(),
            account: "account".into(),
            host: "host".into(),
            peer: "peer".into(),
            keys: ([1; 32], [2; 32]),
            screens: vec![first, other],
            minutes: 30,
        };
        let bytes = serde_json::to_vec(&p).unwrap();
        let restored: Policy = serde_json::from_slice(&bytes).unwrap();
        let live = [first, Panel { id: 5, ..other }];
        assert_eq!(restored.select(&live, 1).unwrap().id, 5);
        assert_eq!(restored.select(&live, 1).unwrap().x, -1920);
        assert!(restored.select(&live, 2).is_err());
        assert!(restored.select(&[first], 0).is_err());
        assert!(
            restored
                .select(
                    &[
                        first,
                        Panel {
                            identity: [4; 16],
                            ..other
                        }
                    ],
                    1
                )
                .is_err()
        );
        assert!(
            restored
                .select(&[first, Panel { x: 1920, ..other }], 0)
                .is_err()
        );
    }
}
