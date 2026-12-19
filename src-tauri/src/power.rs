use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub(crate) struct WakeLease {
    released: bool,
}

impl WakeLease {
    fn new() -> Self {
        Self { released: false }
    }
}

impl Drop for WakeLease {
    fn drop(&mut self) {
        if !self.released {
            self.released = true;
            manager().release();
        }
    }
}

#[derive(Debug)]
pub(crate) struct WakeError;

pub(crate) fn acquire() -> Result<WakeLease, WakeError> {
    manager().acquire()?;
    Ok(WakeLease::new())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RemoteWakeConfig {
    pub enabled: bool,
    pub start_minutes: u16,
    pub end_minutes: u16,
    pub active_weekdays: [bool; 7],
    pub lead_minutes: u16,
}

pub(crate) fn configure_remote_wake(config: RemoteWakeConfig) {
    wake_scheduler().configure(config);
}

struct Manager {
    state: Mutex<State>,
}

struct State {
    holders: usize,
    assertion: Option<platform::Assertion>,
    release_generation: u64,
}

impl Manager {
    fn new() -> Self {
        Self {
            state: Mutex::new(State {
                holders: 0,
                assertion: None,
                release_generation: 0,
            }),
        }
    }

    fn acquire(&self) -> Result<(), WakeError> {
        let mut state = self.state.lock().map_err(|_| WakeError)?;
        state.release_generation = state.release_generation.wrapping_add(1);
        if state.assertion.is_none() {
            state.assertion = Some(platform::acquire()?);
        }
        state.holders += 1;
        Ok(())
    }

    fn release(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.holders == 0 {
            return;
        }
        state.holders -= 1;
        if state.holders > 0 {
            return;
        }
        state.release_generation = state.release_generation.wrapping_add(1);
        let generation = state.release_generation;
        drop(state);
        std::thread::spawn(move || {
            std::thread::sleep(release_grace());
            manager().finalize_release(generation);
        });
    }

    fn finalize_release(&self, generation: u64) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.holders != 0 {
            return;
        }
        if state.release_generation != generation {
            return;
        }
        state.assertion = None;
    }
}

fn manager() -> &'static Manager {
    static MANAGER: OnceLock<Manager> = OnceLock::new();
    MANAGER.get_or_init(Manager::new)
}

struct WakeScheduler {
    state: Mutex<WakeState>,
}

struct WakeState {
    alarm: Option<wake_platform::Alarm>,
}

impl WakeScheduler {
    fn new() -> Self {
        Self {
            state: Mutex::new(WakeState { alarm: None }),
        }
    }

    fn configure(&self, config: RemoteWakeConfig) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.alarm = None;
        if !schedule_valid(config) {
            return;
        }
        let Some((weekday, minute_of_day)) = local_weekday_and_minute() else {
            return;
        };
        let now = std::time::SystemTime::now();
        let Some(next_start) = next_schedule_start(config, weekday, minute_of_day, now) else {
            return;
        };
        let wake_at = next_start
            .checked_sub(Duration::from_secs(u64::from(config.lead_minutes) * 60))
            .unwrap_or(now);
        match wake_platform::arm(wake_at) {
            Ok(alarm) => {
                state.alarm = Some(alarm);
            }
            Err(error) => {
                log::warn!("could not arm remote wake timer: {error}");
            }
        }
    }
}

fn wake_scheduler() -> &'static WakeScheduler {
    static WAKE_SCHEDULER: OnceLock<WakeScheduler> = OnceLock::new();
    WAKE_SCHEDULER.get_or_init(WakeScheduler::new)
}

fn schedule_valid(config: RemoteWakeConfig) -> bool {
    config.enabled
        && config.start_minutes < 24 * 60
        && config.end_minutes <= 24 * 60
        && config.start_minutes < config.end_minutes
        && config.active_weekdays.iter().any(|day| *day)
        && config.lead_minutes <= 180
}

fn next_schedule_start(
    config: RemoteWakeConfig,
    weekday: u8,
    minute_of_day: u16,
    now: std::time::SystemTime,
) -> Option<std::time::SystemTime> {
    if weekday > 6 {
        return None;
    }
    let mut best_delta: Option<u64> = None;
    for day_offset in 0..7u16 {
        let day = (u16::from(weekday) + day_offset) % 7;
        if !config.active_weekdays[usize::from(day)] {
            continue;
        }
        let delta_minutes = if day_offset == 0 {
            if minute_of_day < config.start_minutes {
                u64::from(config.start_minutes - minute_of_day)
            } else {
                continue;
            }
        } else {
            u64::from((24 * 60 - minute_of_day) + (day_offset - 1) * 24 * 60 + config.start_minutes)
        };
        if delta_minutes == 0 {
            continue;
        }
        best_delta = Some(best_delta.map_or(delta_minutes, |old| old.min(delta_minutes)));
    }
    let delta = best_delta?;
    now.checked_add(Duration::from_secs(delta.saturating_mul(60)))
}

#[cfg(unix)]
pub(crate) fn local_weekday_and_minute() -> Option<(u8, u16)> {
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
pub(crate) fn local_weekday_and_minute() -> Option<(u8, u16)> {
    // SAFETY: the binding returns an initialized SYSTEMTIME by value.
    let local = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let minute = local.wHour.checked_mul(60)?.checked_add(local.wMinute)?;
    Some((u8::try_from(local.wDayOfWeek).ok()?, minute))
}

#[cfg(test)]
fn release_grace() -> Duration {
    Duration::from_millis(40)
}

#[cfg(not(test))]
fn release_grace() -> Duration {
    Duration::from_secs(60)
}

#[cfg(test)]
mod platform {
    use super::WakeError;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ACQUIRED: AtomicUsize = AtomicUsize::new(0);
    static RELEASED: AtomicUsize = AtomicUsize::new(0);

    pub(super) struct Assertion;

    pub(super) fn acquire() -> Result<Assertion, WakeError> {
        ACQUIRED.fetch_add(1, Ordering::SeqCst);
        Ok(Assertion)
    }

    impl Drop for Assertion {
        fn drop(&mut self) {
            RELEASED.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub(super) fn reset() {
        ACQUIRED.store(0, Ordering::SeqCst);
        RELEASED.store(0, Ordering::SeqCst);
    }

    pub(super) fn acquired() -> usize {
        ACQUIRED.load(Ordering::SeqCst)
    }

    pub(super) fn released() -> usize {
        RELEASED.load(Ordering::SeqCst)
    }
}

#[cfg(all(not(test), target_os = "macos"))]
mod platform {
    use super::WakeError;
    use std::process::{Child, Command, Stdio};

    pub(super) struct Assertion {
        child: Child,
    }

    pub(super) fn acquire() -> Result<Assertion, WakeError> {
        let pid = std::process::id().to_string();
        let child = Command::new("/usr/bin/caffeinate")
            .arg("-i")
            .arg("-w")
            .arg(pid)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| WakeError)?;
        Ok(Assertion { child })
    }

    impl Drop for Assertion {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(all(not(test), target_os = "windows"))]
mod platform {
    use super::WakeError;
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use std::time::Duration;

    const ES_CONTINUOUS: u32 = 0x8000_0000;
    const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
    const FLAGS: u32 = ES_CONTINUOUS | ES_SYSTEM_REQUIRED;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
    }

    pub(super) struct Assertion {
        stop: Option<mpsc::Sender<()>>,
        worker: Option<JoinHandle<()>>,
    }

    pub(super) fn acquire() -> Result<Assertion, WakeError> {
        let (ready_tx, ready_rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let acquired = unsafe { SetThreadExecutionState(FLAGS) != 0 };
            let _ = ready_tx.send(acquired);
            let _ = stop_rx.recv();
            if acquired {
                unsafe {
                    let _ = SetThreadExecutionState(ES_CONTINUOUS);
                }
            }
        });
        let acquired = ready_rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| WakeError)?;
        if !acquired {
            let _ = stop_tx.send(());
            let _ = worker.join();
            return Err(WakeError);
        }
        Ok(Assertion {
            stop: Some(stop_tx),
            worker: Some(worker),
        })
    }

    impl Drop for Assertion {
        fn drop(&mut self) {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
}

#[cfg(all(not(test), target_os = "linux"))]
mod platform {
    use super::WakeError;
    use std::process::{Child, Command, Stdio};

    pub(super) struct Assertion {
        child: Child,
    }

    pub(super) fn acquire() -> Result<Assertion, WakeError> {
        let child = Command::new("systemd-inhibit")
            .arg("--what=sleep")
            .arg("--mode=block")
            .arg("--who=mesh-talk")
            .arg("--why=remote access grant active")
            .arg("sleep")
            .arg("infinity")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| WakeError)?;
        Ok(Assertion { child })
    }

    impl Drop for Assertion {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod wake_platform {
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
    use std::time::SystemTime;

    static ARMED_AT: AtomicI64 = AtomicI64::new(0);
    static ARMED: AtomicUsize = AtomicUsize::new(0);
    static DISARMED: AtomicUsize = AtomicUsize::new(0);

    #[derive(Debug)]
    pub(super) struct Error(pub(super) &'static str);

    impl std::fmt::Display for Error {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.0)
        }
    }

    pub(super) struct Alarm;

    pub(super) fn arm(when: SystemTime) -> Result<Alarm, Error> {
        let epoch = when
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|_| Error("invalid wake time"))?
            .as_secs() as i64;
        ARMED_AT.store(epoch, Ordering::SeqCst);
        ARMED.fetch_add(1, Ordering::SeqCst);
        Ok(Alarm)
    }

    impl Drop for Alarm {
        fn drop(&mut self) {
            DISARMED.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub(super) fn reset() {
        ARMED_AT.store(0, Ordering::SeqCst);
        ARMED.store(0, Ordering::SeqCst);
        DISARMED.store(0, Ordering::SeqCst);
    }

    pub(super) fn armed() -> usize {
        ARMED.load(Ordering::SeqCst)
    }

    pub(super) fn disarmed() -> usize {
        DISARMED.load(Ordering::SeqCst)
    }
}

#[cfg(all(not(test), target_os = "linux"))]
mod wake_platform {
    use std::process::Command;
    use std::time::SystemTime;

    #[derive(Debug)]
    pub(super) struct Error(pub(super) &'static str);

    impl std::fmt::Display for Error {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.0)
        }
    }

    pub(super) struct Alarm;

    pub(super) fn arm(when: SystemTime) -> Result<Alarm, Error> {
        let epoch = when
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|_| Error("invalid wake time"))?
            .as_secs()
            .to_string();
        let status = Command::new("rtcwake")
            .arg("--mode")
            .arg("no")
            .arg("--time")
            .arg(epoch)
            .status()
            .map_err(|_| Error("could not run rtcwake"))?;
        if !status.success() {
            return Err(Error("rtcwake failed"));
        }
        Ok(Alarm)
    }
}

#[cfg(all(not(test), not(target_os = "linux")))]
mod wake_platform {
    use std::time::SystemTime;

    #[derive(Debug)]
    pub(super) struct Error(pub(super) &'static str);

    impl std::fmt::Display for Error {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.0)
        }
    }

    pub(super) struct Alarm;

    pub(super) fn arm(_: SystemTime) -> Result<Alarm, Error> {
        Err(Error("wake timers currently supported on Linux hosts only"))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        RemoteWakeConfig, acquire, configure_remote_wake, next_schedule_start, platform,
        wake_platform,
    };
    use std::sync::Mutex;
    use std::thread;
    use std::time::{Duration, SystemTime};

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn nested_leases_share_one_assertion() {
        let _guard = TEST_LOCK.lock().expect("test lock");
        platform::reset();
        let first = acquire().expect("first lease");
        let second = acquire().expect("second lease");
        assert_eq!(platform::acquired(), 1);
        drop(first);
        assert_eq!(platform::released(), 0);
        drop(second);
        assert_eq!(platform::released(), 0);
        thread::sleep(super::release_grace() + Duration::from_millis(20));
        assert_eq!(platform::released(), 1);
    }

    #[test]
    fn reacquire_after_release_creates_new_assertion() {
        let _guard = TEST_LOCK.lock().expect("test lock");
        platform::reset();
        let lease = acquire().expect("lease");
        drop(lease);
        assert_eq!(platform::acquired(), 1);
        assert_eq!(platform::released(), 0);
        thread::sleep(super::release_grace() + Duration::from_millis(20));
        assert_eq!(platform::released(), 1);
        let lease = acquire().expect("second");
        assert_eq!(platform::acquired(), 2);
        drop(lease);
        thread::sleep(super::release_grace() + Duration::from_millis(20));
        assert_eq!(platform::released(), 2);
    }

    #[test]
    fn reacquire_within_grace_reuses_existing_assertion() {
        let _guard = TEST_LOCK.lock().expect("test lock");
        platform::reset();
        let first = acquire().expect("first");
        drop(first);
        assert_eq!(platform::acquired(), 1);
        assert_eq!(platform::released(), 0);
        thread::sleep(Duration::from_millis(10));
        let second = acquire().expect("second");
        assert_eq!(platform::acquired(), 1);
        drop(second);
        thread::sleep(super::release_grace() + Duration::from_millis(20));
        assert_eq!(platform::released(), 1);
    }

    #[test]
    fn schedule_clock_returns_local_weekday_and_minute_in_range() {
        let (day, minute) = super::local_weekday_and_minute().expect("local clock");
        assert!(day < 7);
        assert!(minute < 24 * 60);
    }

    #[test]
    fn next_schedule_start_uses_selected_weekday() {
        let schedule = RemoteWakeConfig {
            enabled: true,
            start_minutes: 9 * 60,
            end_minutes: 18 * 60,
            active_weekdays: [false, true, true, true, true, true, true],
            lead_minutes: 5,
        };
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(0);
        let next = next_schedule_start(schedule, 5, 20 * 60, now).expect("next");
        let delta = next.duration_since(now).expect("delta").as_secs();
        assert_eq!(delta, 13 * 3600);
    }

    #[test]
    fn scheduler_arms_and_replaces_alarm() {
        let _guard = TEST_LOCK.lock().expect("test lock");
        wake_platform::reset();
        configure_remote_wake(RemoteWakeConfig {
            enabled: true,
            start_minutes: 9 * 60,
            end_minutes: 18 * 60,
            active_weekdays: [true, true, true, true, true, true, true],
            lead_minutes: 5,
        });
        assert_eq!(wake_platform::armed(), 1);
        configure_remote_wake(RemoteWakeConfig {
            enabled: false,
            start_minutes: 9 * 60,
            end_minutes: 18 * 60,
            active_weekdays: [true, true, true, true, true, true, true],
            lead_minutes: 5,
        });
        assert!(wake_platform::disarmed() >= 1);
    }
}
