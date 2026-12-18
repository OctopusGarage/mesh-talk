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
mod tests {
    use super::{acquire, platform};
    use std::sync::Mutex;
    use std::thread;
    use std::time::Duration;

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
}
