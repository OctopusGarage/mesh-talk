//! One local, non-persistent input authorization. Only the host WebView receives
//! its random capability. The remote channel never supplies native key codes.
pub(crate) mod desktop;
use crate::{
    chat_commands::NodeState,
    commands::CommandError,
    runtime_admission::RuntimeAdmission,
    settings::{RemoteAccessSchedule, SettingsState},
    state::AppState,
};
use std::{
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

unsafe extern "C" {
    #[cfg(all(windows, not(test)))]
    fn mesh_panel_pointer(kind: i32, x: f64, y: f64, delta: i32) -> bool;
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
const SCHEDULE_POLL: Duration = Duration::from_secs(30);
static GRANT: Mutex<Option<Grant>> = Mutex::new(None);

// A suspended machine may advance only the wall clock. Neither clock
// moving backwards may give a capture or an in-flight visit more time.
#[derive(Clone, Copy)]
struct TimeSample {
    steady: Instant,
    wall: SystemTime,
}

impl TimeSample {
    fn now() -> Self {
        Self {
            steady: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    fn fresh_packet(self, at: u64) -> bool {
        self.wall
            .duration_since(UNIX_EPOCH)
            .is_ok_and(|wall| wall.as_millis().abs_diff(u128::from(at)) <= 800)
    }

    fn remaining(self, now: Self, limit: Duration) -> Duration {
        match (
            now.steady.checked_duration_since(self.steady),
            now.wall.duration_since(self.wall),
        ) {
            (Some(steady), Ok(wall)) => limit.saturating_sub(steady.max(wall)),
            _ => Duration::ZERO,
        }
    }
}

#[derive(Clone, Copy)]
struct AccessLimits {
    window: Duration,
    visit: Duration,
}

impl AccessLimits {
    fn parse(hours: Option<u16>, minutes: Option<u16>) -> Result<Self, CommandError> {
        let window = match hours {
            None | Some(8) => WINDOW,
            Some(0) => Duration::MAX,
            Some(h @ (1 | 24 | 168)) => Duration::from_secs(u64::from(h) * 3600),
            _ => return Err(denied()),
        };
        let visit = match minutes {
            None | Some(10) => SESSION,
            Some(0) => window,
            Some(m @ (30 | 60 | 240)) => Duration::from_secs(u64::from(m) * 60),
            _ => return Err(denied()),
        };
        Ok(Self {
            window,
            visit: visit.min(window),
        })
    }
}

struct Capture {
    limits: AccessLimits,
    started: TimeSample,
    _wake: Option<crate::power::WakeLease>,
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
    settings: tauri::State<'_, crate::settings::SettingsState>,
    owner: String,
    invalidated: tauri::ipc::Channel<()>,
    window_hours: Option<u16>,
    visit_minutes: Option<u16>,
) -> Result<u32, CommandError> {
    let limits = AccessLimits::parse(window_hours, visit_minutes)?;
    let mut locked = app.app_lock().subscribe_authorization()?;
    let mut switched = app.session().subscribe_changes();
    RuntimeAdmission::capture(&app, &state, &owner)?;
    let generation = rand::random::<u32>().max(1);
    let started = TimeSample::now();
    let account_settings = settings.get_for_owner(&owner).map_err(|_| denied())?;
    let keep_awake = account_settings.keep_awake_remote_access;
    let schedule = account_settings.remote_access_schedule;
    if !schedule_valid(schedule) || !schedule_allows_now(schedule) {
        return Err(denied());
    }
    let wake = if keep_awake {
        match crate::power::acquire() {
            Ok(lease) => Some(lease),
            Err(_) => {
                log::warn!("linked-input could not acquire keep-awake lease");
                None
            }
        }
    } else {
        None
    };
    let (retired, cancelled) = tokio::sync::oneshot::channel();
    {
        let mut slot = CAPTURE.lock().map_err(|_| denied())?;
        if slot.is_some() {
            return Err(denied());
        }
        *slot = Some(Capture {
            limits,
            started,
            _wake: wake,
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
            _=async {
                if limits.window == Duration::MAX {
                    std::future::pending::<()>().await;
                } else {
                    tokio::time::sleep(started.remaining(TimeSample::now(), limits.window)).await;
                }
            }=>{},
            _=async {
                if !schedule.enabled {
                    std::future::pending::<()>().await;
                }
                loop {
                    tokio::time::sleep(SCHEDULE_POLL).await;
                    if !schedule_allows_now(schedule) {
                        break;
                    }
                }
            }=>{},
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
    panel: Option<desktop::Selected>,
    limits: AccessLimits,
    token: String,
    peer: String,
    owner: String,
    keys: ([u8; 32], [u8; 32]),
    revision: u64,
    admission: RuntimeAdmission,
    display: u64,
    started: TimeSample,
    visits: Visits,
}

#[derive(Default)]
struct Visits {
    seen: Vec<[u8; 36]>,
    active: Option<Visit>,
    limit: Option<Duration>,
}

impl Visits {
    // End can take the grant lock while Begin still awaits runtime admission.
    // Whichever arrives first consumes the ID for the lifetime of this grant.
    fn remember(&mut self, id: &str) -> bool {
        let Ok(id) = <[u8; 36]>::try_from(id.as_bytes()) else {
            return false;
        };
        if self.seen.len() >= 128 || self.seen.contains(&id) {
            return false;
        }
        self.seen.push(id);
        true
    }

    fn begin(
        &mut self,
        id: &str,
        now: TimeSample,
    ) -> Result<tokio::sync::oneshot::Receiver<()>, CommandError> {
        if self.active.is_some() || !self.remember(id) {
            return Err(denied());
        }
        let (retired, cancelled) = tokio::sync::oneshot::channel();
        self.active = Some(Visit {
            _retired: retired,
            id: id.to_owned(),
            next: 1,
            started: now,
            last: now,
            limit: self.limit.unwrap_or(SESSION),
            origin: None,
            dragging: false,
        });
        Ok(cancelled)
    }

    fn end(&mut self, id: &str) {
        if self.active.as_ref().is_some_and(|v| v.id == id) {
            self.active = None;
        } else {
            self.remember(id);
        }
    }
}

struct Visit {
    limit: Duration,
    id: String,
    next: u64,
    started: TimeSample,
    last: TimeSample,
    origin: Option<(i32, i32)>,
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

fn schedule_valid(schedule: RemoteAccessSchedule) -> bool {
    schedule.workday_start_minutes < 24 * 60
        && schedule.workday_end_minutes <= 24 * 60
        && schedule.workday_start_minutes < schedule.workday_end_minutes
        && schedule.active_weekdays.iter().any(|enabled| *enabled)
}

fn schedule_allows_weekday(
    schedule: RemoteAccessSchedule,
    weekday: u8,
    minute_of_day: u16,
) -> bool {
    if !schedule.enabled {
        return true;
    }
    let day_enabled = schedule
        .active_weekdays
        .get(usize::from(weekday))
        .copied()
        .unwrap_or(false);
    if !day_enabled {
        return false;
    }
    minute_of_day >= schedule.workday_start_minutes && minute_of_day < schedule.workday_end_minutes
}

#[cfg(unix)]
fn local_weekday_and_minute() -> Option<(u8, u16)> {
    let mut now: libc::time_t = 0;
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    unsafe {
        if libc::time(&mut now) == -1 {
            return None;
        }
        if libc::localtime_r(&now, local.as_mut_ptr()).is_null() {
            return None;
        }
    }
    let local = unsafe { local.assume_init() };
    let minute = local.tm_hour.checked_mul(60)?.checked_add(local.tm_min)?;
    Some((
        u8::try_from(local.tm_wday).ok()?,
        u16::try_from(minute).ok()?,
    ))
}

#[cfg(windows)]
fn local_weekday_and_minute() -> Option<(u8, u16)> {
    use windows::Win32::System::Time::{GetLocalTime, SYSTEMTIME};
    let mut local = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut local) };
    let minute = u16::from(local.wHour)
        .checked_mul(60)?
        .checked_add(u16::from(local.wMinute))?;
    Some((u8::try_from(local.wDayOfWeek).ok()?, minute))
}

fn schedule_allows_now(schedule: RemoteAccessSchedule) -> bool {
    if !schedule.enabled {
        return true;
    }
    let Some((weekday, minute_of_day)) = local_weekday_and_minute() else {
        return false;
    };
    schedule_allows_weekday(schedule, weekday, minute_of_day)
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
    now: TimeSample,
    input: Input,
    display: Option<u64>,
) -> Result<(), CommandError> {
    let v = active
        .as_mut()
        .filter(|v| v.id == session && v.next == seq)
        .ok_or_else(denied)?;
    if v.remaining(now).is_zero() || !display.is_some_and(|screen| v.apply(input, screen)) {
        // A partial native post may leave the primary button held.
        *active = None;
        return Err(denied());
    }
    v.next += 1;
    v.last = now;
    Ok(())
}

impl Visit {
    fn remaining(&self, now: TimeSample) -> Duration {
        self.started
            .remaining(now, self.limit)
            .min(self.last.remaining(now, SILENCE))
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
                let (ox, oy) = self.origin.unwrap_or_default();
                let (x, y) = (x + f64::from(ox), y + f64::from(oy));
                // SAFETY: use only the host-authorized origin, never remote offsets.
                let posted = unsafe {
                    #[cfg(all(windows, not(test)))]
                    if self.origin.is_some() {
                        mesh_panel_pointer(kind, x, y, delta)
                    } else {
                        mesh_input_pointer(kind, x, y, delta)
                    }
                    #[cfg(any(not(windows), test))]
                    mesh_input_pointer(kind, x, y, delta)
                };
                if !posted {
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
                let selected = active
                    .as_ref()
                    .filter(|c| c.generation == capture)
                    .ok_or_else(denied)?;
                let started = selected.started;
                let limits = selected.limits;
                let mut slot = GRANT.lock().map_err(|_| denied())?;
                if slot.is_some()
                    || started
                        .remaining(TimeSample::now(), limits.window)
                        .is_zero()
                {
                    return Err(denied());
                }
                *slot = Some(Grant {
                    panel: None,
                    token: token.clone(),
                    peer: peer.clone(),
                    keys,
                    owner: owner.clone(),
                    revision,
                    admission: admission.clone(),
                    display: screen,
                    started,
                    limits,
                    visits: Visits {
                        limit: Some(limits.visit),
                        ..Default::default()
                    },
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
        g.visits.end(&id);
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
    let (admission, revision, keys, panel) = {
        let slot = GRANT.lock().map_err(|_| denied())?;
        let g = slot
            .as_ref()
            .filter(|g| g.token == token && g.peer == peer && g.owner == owner)
            .ok_or_else(denied)?;
        (g.admission.clone(), g.revision, g.keys, g.panel)
    };
    let mut watchdog = None;
    admission
        .with_runtime(|runtime| {
            let prefs = settings.get_for_owner(&owner)?;
            if !prefs.calls_enabled
                || !prefs.optional_features.remote_control
                || !runtime
                    .handle()
                    .linked_devices()
                    .iter()
                    .any(|d| (d.public.ed25519_pub, d.public.x25519_pub) == keys)
            {
                return Err(denied());
            }
            let screen = match panel {
                Some(p) => desktop::valid(p).then(|| p.screen.geometry()),
                None => display().ok(),
            };
            app.app_lock().with_unchanged_revision(revision, || {
                let mut slot = GRANT.lock().map_err(|_| denied())?;
                let g = slot
                    .as_mut()
                    .filter(|g| g.token == token)
                    .ok_or_else(denied)?;
                let now = TimeSample::now();
                if g.started.remaining(now, g.limits.window).is_zero() {
                    *slot = None;
                    return Err(denied());
                }
                // Check visit identity and order before retiring a held drag.
                // A delayed packet from an older visit must leave its successor alone.
                let screen = screen.filter(|&display| display == g.display && now.fresh_packet(at));
                if let Input::Begin { width, height } = input {
                    let screen = screen.ok_or_else(denied)?;
                    if seq != 0 || !matches_screen(screen, width, height) {
                        return Err(denied());
                    }
                    let cancelled = g.visits.begin(&session, now)?;
                    if let Some(v) = g.visits.active.as_mut() {
                        v.origin = panel.map(|p| (p.screen.x, p.screen.y));
                    }
                    watchdog = Some((cancelled, now, g.started, g.limits.window));
                    return Ok(());
                }
                apply_to_visit(&mut g.visits.active, &session, seq, now, input, screen)
            })
        })
        .await?;
    if let Some((mut cancelled, started, capture_started, window)) = watchdog {
        tauri::async_runtime::spawn(async move {
            let now = TimeSample::now();
            let mut delay = started
                .remaining(now, SILENCE)
                .min(capture_started.remaining(now, window));
            loop {
                tokio::select! {
                    _=&mut cancelled=>return,
                    _=tokio::time::sleep(delay)=>{}
                }
                let Ok(mut slot) = GRANT.lock() else { return };
                let Some(g) = slot.as_mut().filter(|g| g.token == token) else {
                    return;
                };
                let Some(v) = g.visits.active.as_ref().filter(|v| v.id == session) else {
                    return;
                };
                let now = TimeSample::now();
                let grant_left = g.started.remaining(now, g.limits.window);
                if grant_left.is_zero() {
                    *slot = None;
                    return;
                }
                delay = v.remaining(now).min(grant_left);
                if delay.is_zero() {
                    g.visits.active = None;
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
    fn cancellation_before_begin_cannot_reserve_the_next_visit() {
        let mut visits = Visits::default();
        let old = "11111111-1111-4111-8111-111111111111";
        let next = "22222222-2222-4222-8222-222222222222";
        let now = TimeSample::now();
        visits.end(old);
        visits.end(old);
        assert!(visits.begin(old, now).is_err());
        assert!(visits.active.is_none());
        let mut watchdog = visits.begin(next, now).unwrap();
        visits.end(old);
        assert_eq!(visits.active.as_ref().unwrap().id, next);
        assert!(matches!(
            watchdog.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        visits.end(next);
        assert!(matches!(
            watchdog.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
        assert!(visits.begin(next, now).is_err());
        assert_eq!(visits.seen.len(), 2);
    }

    #[test]
    fn early_cancellation_is_bounded_and_cannot_release_another_drag() {
        let mut visits = Visits::default();
        let now = TimeSample::now();
        let active = "11111111-1111-4111-8111-111111111111";
        let cancelled = "22222222-2222-4222-8222-222222222222";
        visits.end("bad");
        assert!(visits.seen.is_empty());
        let _watchdog = visits.begin(active, now).unwrap();
        visits.active.as_mut().unwrap().dragging = true;
        POINTER.with_borrow_mut(Vec::clear);
        visits.end(cancelled);
        assert!(POINTER.with_borrow(Vec::is_empty));
        visits.end(active);
        visits.end(active);
        POINTER.with_borrow_mut(|events| assert_eq!(std::mem::take(events), [-1]));
        assert!(visits.begin(cancelled, now).is_err());
        for i in 0..200 {
            visits.end(&format!("aaaaaaaa-aaaa-4aaa-aaaa-{i:012x}"));
        }
        assert_eq!(visits.seen.len(), 128);
        assert!(
            visits
                .begin("33333333-3333-4333-8333-333333333333", now)
                .is_err()
        );
        let mut replacement = Visits::default();
        assert!(replacement.begin(cancelled, now).is_ok());
    }

    #[test]
    fn selected_access_limits_bound_native_input() {
        let defaults = AccessLimits::parse(None, None).unwrap();
        assert_eq!((defaults.window, defaults.visit), (WINDOW, SESSION));
        assert!(AccessLimits::parse(Some(7), None).is_err());
        assert!(AccessLimits::parse(None, Some(61)).is_err());
        let bounded = AccessLimits::parse(Some(1), Some(240)).unwrap();
        assert_eq!(bounded.visit, Duration::from_secs(3600));
        let limits = AccessLimits::parse(Some(0), Some(0)).unwrap();
        assert_eq!(limits.visit, Duration::MAX);
        let start = TimeSample::now();
        let mut visits = Visits {
            limit: Some(limits.visit),
            ..Default::default()
        };
        let _lease = visits
            .begin("11111111-1111-4111-8111-111111111111", start)
            .unwrap();
        let visit = visits.active.as_mut().unwrap();
        let later = TimeSample {
            wall: start.wall + WINDOW,
            steady: start.steady + WINDOW,
        };
        assert!(visit.remaining(later).is_zero());
        visit.last = later;
        assert_eq!(visit.remaining(later), SILENCE);
    }

    #[test]
    fn rejects_other_visits_duplicate_input_and_silence() {
        let now = TimeSample::now();
        let visit = Visit {
            _retired: tokio::sync::oneshot::channel().0,
            id: "a".into(),
            next: 4,
            started: now,
            last: now,
            limit: SESSION,
            origin: None,
            dragging: false,
        };
        let mut active = Some(visit);
        for (id, seq) in [("b", 4), ("a", 3), ("a", 5)] {
            assert!(apply_to_visit(&mut active, id, seq, now, Input::Pulse, Some(1)).is_err());
        }
        assert!(apply_to_visit(&mut active, "a", 4, now, Input::Pulse, Some(1)).is_ok());
        let late = TimeSample {
            steady: now.steady + SILENCE,
            ..now
        };
        assert!(apply_to_visit(&mut active, "a", 5, late, Input::Pulse, Some(1)).is_err());
        assert!(active.is_none());
    }
    #[test]
    fn capture_deadline_uses_the_earlier_clock_and_rejects_rollback() {
        let start = TimeSample::now();
        let tick = Duration::from_millis(1);
        for (steady, wall, left) in [
            (WINDOW - tick, Duration::ZERO, tick),
            (Duration::ZERO, WINDOW - tick, tick),
            (WINDOW, Duration::ZERO, Duration::ZERO),
            (Duration::ZERO, WINDOW, Duration::ZERO),
        ] {
            let now = TimeSample {
                steady: start.steady + steady,
                wall: start.wall + wall,
            };
            assert_eq!(start.remaining(now, WINDOW), left);
        }
        for future in [
            TimeSample {
                steady: start.steady + tick,
                ..start
            },
            TimeSample {
                wall: start.wall + tick,
                ..start
            },
        ] {
            assert!(future.remaining(start, WINDOW).is_zero());
        }
    }

    #[test]
    fn packet_age_is_checked_in_both_directions() {
        let now = TimeSample {
            steady: Instant::now(),
            wall: UNIX_EPOCH + Duration::from_secs(2),
        };
        assert!(now.fresh_packet(1200));
        assert!(now.fresh_packet(2800));
        assert!(!now.fresh_packet(1199));
        assert!(!now.fresh_packet(2801));
        assert!(!now.fresh_packet(u64::MAX));
    }

    #[test]
    fn delayed_input_cannot_resume_or_hold_a_drag_after_interruption() {
        let start = TimeSample::now();
        let display = (1920 << 16) | 1080;
        let resumed = TimeSample {
            wall: start.wall + SILENCE,
            ..start
        };
        let expired = TimeSample {
            wall: start.wall + SESSION,
            ..start
        };
        // A recent heartbeat cannot extend the absolute visit limit.
        for (last, now, screen) in [
            (start, resumed, Some(display)),
            (expired, expired, Some(display)),
            (start, start, None),
        ] {
            let (retired, mut cancelled) = tokio::sync::oneshot::channel();
            let mut active = Some(Visit {
                id: "new".into(),
                next: 1,
                started: start,
                last,
                limit: SESSION,
                origin: None,
                dragging: true,
                _retired: retired,
            });
            assert!(apply_to_visit(&mut active, "old", 1, now, Input::Pulse, screen).is_err());
            assert!(active.is_some());
            let release = Input::Point {
                action: Action::Up,
                x: 0.75,
                y: 0.25,
                delta: 0,
            };
            assert!(apply_to_visit(&mut active, "new", 1, now, release, screen).is_err());
            assert!(active.is_none());
            assert!(matches!(
                cancelled.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed)
            ));
            assert!(
                apply_to_visit(&mut active, "new", 1, start, Input::Pulse, Some(display)).is_err()
            );
            POINTER.with_borrow_mut(|events| assert_eq!(std::mem::take(events), [-1]));
        }
    }

    #[test]
    fn normal_and_interrupted_drags_release_once() {
        let now = TimeSample::now();
        let visit = || Visit {
            id: "test".into(),
            next: 1,
            last: now,
            started: now,
            limit: SESSION,
            origin: None,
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
        let mut apply = |id, x| {
            apply_to_visit(
                &mut active,
                id,
                1,
                now,
                pointer(Action::Up, x),
                Some(display),
            )
        };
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

    #[test]
    fn schedule_allows_configured_days_only() {
        let schedule = RemoteAccessSchedule {
            enabled: true,
            workday_start_minutes: 9 * 60,
            workday_end_minutes: 18 * 60,
            active_weekdays: [false, true, true, true, true, true, true],
        };
        assert!(schedule_valid(schedule));
        for (weekday, minute, allowed) in [
            (1, 9 * 60, true),
            (3, 12 * 60 + 15, true),
            (5, 17 * 60 + 59, true),
            (6, 11 * 60, true),
            (0, 11 * 60, false),
            (5, 18 * 60, false),
            (2, 8 * 60 + 59, false),
            (7, 11 * 60, false),
        ] {
            assert_eq!(schedule_allows_weekday(schedule, weekday, minute), allowed);
        }
    }

    #[test]
    fn rejects_invalid_schedule_bounds() {
        for schedule in [
            RemoteAccessSchedule {
                enabled: true,
                workday_start_minutes: 600,
                workday_end_minutes: 600,
                active_weekdays: [false, true, true, true, true, true, false],
            },
            RemoteAccessSchedule {
                enabled: true,
                workday_start_minutes: 1200,
                workday_end_minutes: 600,
                active_weekdays: [false, true, true, true, true, true, false],
            },
            RemoteAccessSchedule {
                enabled: true,
                workday_start_minutes: 1500,
                workday_end_minutes: 1600,
                active_weekdays: [false, true, true, true, true, true, false],
            },
            RemoteAccessSchedule {
                enabled: true,
                workday_start_minutes: 540,
                workday_end_minutes: 1500,
                active_weekdays: [false, true, true, true, true, true, false],
            },
            RemoteAccessSchedule {
                enabled: true,
                workday_start_minutes: 540,
                workday_end_minutes: 1080,
                active_weekdays: [false, false, false, false, false, false, false],
            },
        ] {
            assert!(!schedule_valid(schedule));
        }
    }
}
