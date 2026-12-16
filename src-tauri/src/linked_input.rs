//! One local, non-persistent input authorization. Only the host WebView receives
//! its random capability. The remote channel never supplies native key codes.
use crate::{
    chat_commands::NodeState, commands::CommandError, runtime_admission::RuntimeAdmission,
    settings::SettingsState, state::AppState,
};
use std::{
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

unsafe extern "C" {
    fn mesh_input_display() -> u64;
    #[cfg(not(test))]
    fn mesh_input_pointer(kind: i32, x: f64, y: f64, delta: i32) -> bool;
    #[cfg(not(test))]
    fn mesh_cancel_drag();
    #[cfg(not(test))]
    fn mesh_input_key(code: u16, command: bool, text: *const u16, length: usize) -> bool;
}

// Unit tests never post to the developer's desktop.
#[cfg(test)]
thread_local! {
    static POINTER:std::cell::RefCell<Vec<i32>>=const{std::cell::RefCell::new(Vec::new())};
}
#[cfg(test)]
unsafe fn mesh_input_pointer(kind: i32, _: f64, _: f64, _: i32) -> bool {
    POINTER.with_borrow_mut(|events| events.push(kind));
    true
}
#[cfg(test)]
unsafe fn mesh_cancel_drag() {
    POINTER.with_borrow_mut(|events| events.push(-1));
}
#[cfg(test)]
unsafe fn mesh_input_key(_: u16, _: bool, _: *const u16, _: usize) -> bool {
    true
}

const WINDOW: Duration = Duration::from_secs(8 * 3600);
const SESSION: Duration = Duration::from_secs(600);
const SILENCE: Duration = Duration::from_secs(4);
static GRANT: Mutex<Option<Grant>> = Mutex::new(None);

struct Capture {
    #[cfg(windows)]
    observer: usize,
    generation: u32,
    invalidated: tauri::ipc::Channel<()>,
    _retired: tokio::sync::oneshot::Sender<()>,
}
static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);
#[cfg(windows)]
unsafe extern "C" {
    fn mesh_watch_display(generation: u32, retire: extern "C" fn(u32)) -> usize;
    fn mesh_unwatch_display(observer: usize, generation: u32);
}
#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn mesh_watch_display(generation: u32, retire: extern "C" fn(u32));
    fn mesh_unwatch_display(generation: u32);
}

fn retire_capture(generation: u32, notify: bool) {
    let retired = {
        let Ok(mut capture) = CAPTURE.lock() else {
            return;
        };
        if capture.as_ref().is_none_or(|c| c.generation != generation) {
            return;
        }
        // Authorization takes the same capture -> grant order. Do not call
        // notification center or the WebView under either lock.
        if let Ok(mut slot) = GRANT.lock() {
            *slot = None;
        }
        capture.take()
    };
    // SAFETY: the generation selects only this registration.
    unsafe {
        #[cfg(target_os = "macos")]
        mesh_unwatch_display(generation);
        #[cfg(windows)]
        if let Some(c) = &retired {
            mesh_unwatch_display(c.observer, generation);
        }
    }
    if notify && let Some(c) = retired {
        let _ = c.invalidated.send(());
    }
}
extern "C" fn interrupted(generation: u32) {
    retire_capture(generation, true)
}

#[tauri::command]
pub(crate) async fn watch_linked_display(
    handle: tauri::AppHandle,
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    invalidated: tauri::ipc::Channel<()>,
) -> Result<u32, CommandError> {
    let mut locked = app.app_lock().subscribe_authorization()?;
    let mut switched = app.session().subscribe_changes();
    RuntimeAdmission::capture(&app, &state, &owner)?;
    let generation = rand::random::<u32>().max(1);
    let (retired, cancelled) = tokio::sync::oneshot::channel();
    {
        let mut slot = CAPTURE.lock().map_err(|_| denied())?;
        if slot.is_some() {
            return Err(denied());
        }
        *slot = Some(Capture {
            #[cfg(windows)]
            observer: 0,
            generation,
            invalidated,
            _retired: retired,
        });
    }
    // SAFETY: registration has no borrowed data. Queued notifications carry
    // the original generation and cannot retire a replacement.
    #[cfg(target_os = "macos")]
    {
        let _ = handle;
        unsafe { mesh_watch_display(generation, interrupted) }
    }
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            _=locked.changed()=>{},
            _=switched.changed()=>{},
            _=tokio::time::sleep(WINDOW)=>{},
            _=cancelled=>return,
        }
        retire_capture(generation, true);
    });
    #[cfg(windows)]
    if !install_observer(handle, generation).await {
        retire_capture(generation, false);
        return Err(denied());
    }
    Ok(generation)
}

#[cfg(windows)]
async fn install_observer(handle: tauri::AppHandle, generation: u32) -> bool {
    let (done, result) = tokio::sync::oneshot::channel();
    if handle
        .run_on_main_thread(move || {
            // No registration or window destruction under the capture lock.
            // SAFETY: only a numeric handle and a static callback cross the boundary.
            let observer = unsafe { mesh_watch_display(generation, interrupted) };
            if observer == 0 {
                return;
            }
            let installed = CAPTURE.lock().is_ok_and(|mut slot| {
                if let Some(c) = slot.as_mut().filter(|c| c.generation == generation) {
                    c.observer = observer;
                    return true;
                }
                false
            });
            if !installed {
                // SAFETY: a retired generation can only close its own hidden window.
                unsafe { mesh_unwatch_display(observer, generation) };
            } else if done.send(()).is_err() {
                retire_capture(generation, false);
            }
        })
        .is_err()
    {
        return false;
    }
    matches!(
        tokio::time::timeout(Duration::from_secs(5), result).await,
        Ok(Ok(()))
    )
}
#[tauri::command]
pub(crate) fn unwatch_linked_display(generation: u32) {
    retire_capture(generation, false)
}

struct Grant {
    token: String,
    peer: String,
    owner: String,
    keys: ([u8; 32], [u8; 32]),
    revision: u64,
    admission: RuntimeAdmission,
    display: u64,
    expires: Instant,
    seen: Vec<String>,
    active: Option<Visit>,
}
struct Visit {
    id: String,
    next: u64,
    expires: Instant,
    last: Instant,
    dragging: bool,
    _retired: tokio::sync::oneshot::Sender<()>,
}

impl Drop for Visit {
    fn drop(&mut self) {
        if self.dragging {
            // SAFETY: only release the primary button posted by this visit.
            unsafe {
                mesh_cancel_drag();
            }
        }
    }
}

fn denied() -> CommandError {
    CommandError::Authorization("Remote input unavailable".into())
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Input {
    Begin {
        width: u32,
        height: u32,
    },
    Pulse,
    Point {
        action: Action,
        x: f64,
        y: f64,
        delta: i32,
    },
    Key {
        key: String,
        command: bool,
    },
}
#[derive(serde::Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Action {
    Move,
    Down,
    Up,
    Secondary,
    Wheel,
}

fn keyboard(key: &str, command: bool) -> Option<(u16, Vec<u16>)> {
    let (mac, windows) = if command {
        match key {
            "a" => (0, 65),
            "c" => (8, 67),
            "v" => (9, 86),
            "x" => (7, 88),
            "z" => (6, 90),
            "s" => (1, 83),
            _ => return None,
        }
    } else {
        match key {
            "Enter" => (36, 13),
            "Tab" => (48, 9),
            "Backspace" => (51, 8),
            "Delete" => (117, 46),
            "ArrowLeft" => (123, 37),
            "ArrowRight" => (124, 39),
            "ArrowDown" => (125, 40),
            "ArrowUp" => (126, 38),
            _ if key.chars().count() == 1 && !key.chars().any(char::is_control) => {
                return Some((0, key.encode_utf16().collect()));
            }
            _ => return None,
        }
    };
    Some((if cfg!(windows) { windows } else { mac }, Vec::new()))
}
fn dimensions(display: u64) -> (u32, u32) {
    ((display >> 16) as u16 as u32, display as u16 as u32)
}
fn matches_screen(display: u64, w: u32, h: u32) -> bool {
    let (a, b) = dimensions(display);
    w > 0
        && h > 0
        && a > 0
        && b > 0
        && (w as f64 * b as f64 - h as f64 * a as f64).abs() <= (a + b) as f64
}

fn apply_to_visit(
    active: &mut Option<Visit>,
    session: &str,
    seq: u64,
    now: Instant,
    input: Input,
    display: u64,
) -> Result<(), CommandError> {
    let v = active
        .as_mut()
        .filter(|v| v.valid(session, seq, now))
        .ok_or_else(denied)?;
    if !v.apply(input, display) {
        // A partial native post may leave the primary button held.
        *active = None;
        return Err(denied());
    }
    v.next += 1;
    v.last = now;
    Ok(())
}

impl Visit {
    fn valid(&self, id: &str, seq: u64, now: Instant) -> bool {
        self.id == id
            && self.next == seq
            && now < self.expires
            && now.duration_since(self.last) < SILENCE
    }
    fn apply(&mut self, input: Input, display: u64) -> bool {
        match input {
            Input::Begin { .. } => false,
            Input::Pulse => true,
            Input::Key { key, command } => {
                let Some((code, text)) = keyboard(&key, command) else {
                    return false;
                };
                // SAFETY: the buffer lives through both synchronous event creations.
                unsafe { mesh_input_key(code, command, text.as_ptr(), text.len()) }
            }
            Input::Point {
                action,
                x,
                y,
                delta,
            } => {
                if !(0.0..=1.0).contains(&x)
                    || !(0.0..=1.0).contains(&y)
                    || !(-600..=600).contains(&delta)
                {
                    return false;
                }
                let (w, h) = dimensions(display);
                let x = x * f64::from(w - 1);
                let y = y * f64::from(h - 1);
                let kind = match (action, self.dragging) {
                    (Action::Move, false) => 0,
                    (Action::Down, false) => 1,
                    (Action::Move, true) => 2,
                    (Action::Up, true) => 3,
                    (Action::Secondary, false) => 4,
                    (Action::Wheel, false) => 5,
                    _ => return false,
                };
                // SAFETY: checked single-display coordinates, bounded scroll and known action.
                if !unsafe { mesh_input_pointer(kind, x, y, delta) } {
                    return false;
                }
                self.dragging = matches!(kind, 1 | 2);
                true
            }
        }
    }
}

fn display() -> Result<u64, CommandError> {
    // SAFETY: read-only permission and console check with no caller-owned pointers.
    match unsafe { mesh_input_display() } {
        0 => Err(denied()),
        value => Ok(value),
    }
}

#[tauri::command]
pub(crate) async fn authorize_linked_input(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    settings: tauri::State<'_, SettingsState>,
    owner: String,
    peer: String,
    host: bool,
    generation: u32,
    password: Option<String>,
) -> Result<String, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let revision = app.app_lock().authorization_revision()?;
    if !host {
        return Err(denied());
    }
    let capture = CAPTURE
        .lock()
        .map_err(|_| denied())?
        .as_ref()
        .ok_or_else(denied)?
        .generation;
    if capture != generation {
        return Err(denied());
    }
    let screen = display()?;
    let check = |runtime: &mesh_talk_core::node::NodeRuntime| {
        crate::linked_controller::linked_keys(runtime, &settings, &owner, &peer)
    };
    let keys = admission.with_runtime(check).await?;
    let proof = crate::app_lock::SensitiveAction::verify(
        &app,
        admission.lease(),
        password,
        "allow the selected linked PC to use your mouse and keyboard",
    )
    .await?;
    if display()? != screen {
        return Err(denied());
    }
    let token = hex::encode(rand::random::<[u8; 32]>());
    admission
        .with_runtime(|runtime| {
            if check(runtime)? != keys {
                return Err(denied());
            }
            proof.commit_at_revision(revision, || {
                let active = CAPTURE.lock().map_err(|_| denied())?;
                if active.as_ref().map(|c| c.generation) != Some(capture) {
                    return Err(denied());
                }
                let mut slot = GRANT.lock().map_err(|_| denied())?;
                if slot.is_some() {
                    return Err(denied());
                }
                *slot = Some(Grant {
                    token: token.clone(),
                    peer: peer.clone(),
                    keys,
                    owner: owner.clone(),
                    revision,
                    admission: admission.clone(),
                    display: screen,
                    expires: Instant::now() + WINDOW,
                    seen: Vec::new(),
                    active: None,
                });
                Ok(())
            })
        })
        .await?;
    Ok(token)
}

#[tauri::command]
pub(crate) fn end_linked_input(token: String, session: Option<String>) {
    let Ok(mut slot) = GRANT.lock() else { return };
    let Some(g) = slot.as_mut().filter(|g| g.token == token) else {
        return;
    };
    if let Some(id) = session {
        if g.active.as_ref().is_some_and(|v| v.id == id) {
            g.active = None
        }
    } else {
        *slot = None;
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Packet {
    token: String,
    session: String,
    peer: String,
    seq: u64,
    at: u64,
    input: Input,
}
#[tauri::command]
pub(crate) async fn linked_input(
    app: tauri::State<'_, AppState>,
    settings: tauri::State<'_, SettingsState>,
    owner: String,
    packet: Packet,
) -> Result<(), CommandError> {
    let Packet {
        token,
        session,
        peer,
        seq,
        at,
        input,
    } = packet;
    let (admission, revision, keys) = {
        let slot = GRANT.lock().map_err(|_| denied())?;
        let g = slot
            .as_ref()
            .filter(|g| g.token == token && g.peer == peer && g.owner == owner)
            .ok_or_else(denied)?;
        (g.admission.clone(), g.revision, g.keys)
    };
    let mut watchdog = None;
    admission
        .with_runtime(|runtime| {
            if !settings.get_for_owner(&owner)?.calls_enabled
                || !runtime
                    .handle()
                    .linked_devices()
                    .iter()
                    .any(|d| (d.public.ed25519_pub, d.public.x25519_pub) == keys)
            {
                return Err(denied());
            }
            let screen = display()?;
            app.app_lock().with_unchanged_revision(revision, || {
                let mut slot = GRANT.lock().map_err(|_| denied())?;
                let g = slot
                    .as_mut()
                    .filter(|g| g.token == token)
                    .ok_or_else(denied)?;
                let now = Instant::now();
                let wall = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| denied())?
                    .as_millis();
                if now >= g.expires || screen != g.display || wall.abs_diff(u128::from(at)) > 800 {
                    return Err(denied());
                }
                if let Input::Begin { width, height } = input {
                    if seq != 0
                        || session.len() != 36
                        || g.active.is_some()
                        || g.seen.len() >= 128
                        || g.seen.contains(&session)
                        || !matches_screen(screen, width, height)
                    {
                        return Err(denied());
                    }
                    g.seen.push(session.clone());
                    let (retired, cancelled) = tokio::sync::oneshot::channel();
                    watchdog = Some(cancelled);
                    g.active = Some(Visit {
                        _retired: retired,
                        id: session.clone(),
                        next: 1,
                        expires: now + SESSION,
                        last: now,
                        dragging: false,
                    });
                    return Ok(());
                }
                apply_to_visit(&mut g.active, &session, seq, now, input, screen)
            })
        })
        .await?;
    if let Some(mut cancelled) = watchdog {
        tauri::async_runtime::spawn(async move {
            let mut delay = SILENCE;
            loop {
                tokio::select! {
                    _=&mut cancelled=>return,
                    _=tokio::time::sleep(delay)=>{}
                }
                let Ok(mut slot) = GRANT.lock() else { return };
                let Some(g) = slot.as_mut().filter(|g| g.token == token) else {
                    return;
                };
                let Some(v) = g.active.as_ref().filter(|v| v.id == session) else {
                    return;
                };
                let now = Instant::now();
                delay = (v.last + SILENCE)
                    .min(v.expires)
                    .min(g.expires)
                    .saturating_duration_since(now);
                if delay.is_zero() {
                    g.active = None;
                    return;
                }
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_other_visits_duplicate_input_and_silence() {
        let now = Instant::now();
        let visit = Visit {
            _retired: tokio::sync::oneshot::channel().0,
            id: "a".into(),
            next: 4,
            expires: now + SESSION,
            last: now,
            dragging: false,
        };
        assert!(visit.valid("a", 4, now));
        assert!(!visit.valid("b", 4, now));
        assert!(!visit.valid("a", 3, now));
        assert!(!visit.valid("a", 5, now));
        assert!(!visit.valid("a", 4, now + SILENCE));
    }
    #[test]
    fn normal_and_interrupted_drags_release_once() {
        let now = Instant::now();
        let visit = || Visit {
            id: "test".into(),
            next: 1,
            last: now,
            expires: now + SESSION,
            dragging: false,
            _retired: tokio::sync::oneshot::channel().0,
        };
        let pointer = |action, x| Input::Point {
            action,
            x,
            y: 0.75,
            delta: 0,
        };
        let display = (1920 << 16) | 1080;
        let mut v = visit();
        assert!(v.apply(pointer(Action::Down, 0.1), display));
        assert!(v.apply(pointer(Action::Up, 0.9), display));
        drop(v);
        POINTER.with_borrow_mut(|events| assert_eq!(std::mem::take(events), [1, 3]));

        let mut v = visit();
        assert!(!v.apply(pointer(Action::Down, 1.1), display));
        assert!(!v.apply(pointer(Action::Up, 0.5), display));
        assert!(v.apply(pointer(Action::Down, 0.5), display));
        assert!(!v.apply(pointer(Action::Down, 0.5), display));
        assert!(v.apply(pointer(Action::Move, 0.25), display));
        let mut active = Some(v);
        let mut apply =
            |id, x| apply_to_visit(&mut active, id, 1, now, pointer(Action::Up, x), display);
        assert!(apply("other", 0.3).is_err());
        POINTER.with_borrow(|events| assert_eq!(events.as_slice(), [1, 2]));
        assert!(apply("test", f64::NAN).is_err());
        assert!(active.is_none());
        POINTER.with_borrow_mut(|events| assert_eq!(std::mem::take(events), [1, 2, -1]));
    }
    #[test]
    fn bounds_keys_and_monitor_geometry() {
        assert!(matches_screen((1920 << 16) | 1080, 3840, 2160));
        assert!(!matches_screen((1920 << 16) | 1080, 1080, 1920));
        assert!(keyboard("字", false).is_some());
        for key in ["Escape", "Meta", "\n", "F12", "multiple"] {
            assert!(keyboard(key, false).is_none());
        }
        assert!(keyboard("q", true).is_none());
        assert!(keyboard("c", true).is_some());
    }
}
