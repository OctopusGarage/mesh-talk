//! One ledger per local participant profile. Reserve durable credit in blocks so
//! no socket write holds a database lock and media never waits for storage.
use super::now;
use crate::{
    eventlog::LogError, node::runtime_work::RuntimeWork, storage::profile::context::ProfileStorage,
};
use rusqlite::{Connection, OptionalExtension};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::Notify;

const MIB: u64 = 1024 * 1024;
const EXTRA: u64 = 500 * MIB;
const SCHEMA: &str = "CREATE TABLE assistance_daily (id INTEGER PRIMARY KEY CHECK(id=1), reset INTEGER NOT NULL, charged INTEGER NOT NULL);";

#[derive(Default)]
struct State {
    limit_mib: u32,
    extra_until: u64,
    reset: u64,
    used: u64,
    pending: u64,
    prepaid: u64,
    writing: bool,
    retry_after: u64,
}

impl State {
    fn limit(&self) -> u64 {
        u64::from(self.limit_mib) * MIB
            + if self.limit_mib != 0 && self.extra_until == self.reset && self.reset != 0 {
                EXTRA
            } else {
                0
            }
    }
    fn exhausted(&self, time: u64) -> bool {
        self.limit_mib != 0 && time < self.reset && self.used >= self.limit()
    }
}

#[derive(Default)]
pub(crate) struct Budget {
    owner: OnceLock<(Arc<ProfileStorage>, Arc<RuntimeWork>)>,
    state: Mutex<State>,
    ready: Notify,
    pub(super) changed: Notify,
}

fn unsigned(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value = row.get::<_, i64>(index)?;
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
}

fn tomorrow(c: &Connection) -> Result<u64, LogError> {
    // Resolve the next local midnight, including 23/25-hour days.
    Ok(c.query_row(
        "SELECT unixepoch(date('now','localtime','+1 day'),'utc')",
        [],
        |r| unsigned(r, 0),
    )?)
}

fn save(storage: &ProfileStorage, reset: u64, charged: u64) -> Result<(), LogError> {
    storage.database().transaction(|c| {
        if !c.table_exists(None, "assistance_daily")? {
            c.execute_batch(SCHEMA)?;
        }
        c.execute("INSERT INTO assistance_daily VALUES(1,?1,?2) ON CONFLICT(id) DO UPDATE SET reset=excluded.reset,charged=excluded.charged", (
             i64::try_from(reset).map_err(|_|LogError::RepositoryCounterExhausted)?,
             i64::try_from(charged).map_err(|_|LogError::RepositoryCounterExhausted)?
        ))?;
        Ok(())
    })
}

pub(super) struct Snapshot {
    pub limit_mib: u32,
    pub extra_until: u64,
    pub limit: u64,
    pub used: u64,
    pub reset: u64,
    pub exhausted: bool,
}

impl Budget {
    pub(in crate::node) fn open(
        &self,
        storage: Arc<ProfileStorage>,
        work: Arc<RuntimeWork>,
    ) -> Result<(), LogError> {
        let (reset, used) = storage.database().read(|c| {
            if c.table_exists(None, "assistance_daily")? {
                crate::storage::profile::manifest::validate_ddl(c, SCHEMA)?;
                if let Some((reset, used)) = c
                    .query_row(
                        "SELECT reset,charged FROM assistance_daily WHERE id=1",
                        [],
                        |r| Ok((unsigned(r, 0)?, unsigned(r, 1)?)),
                    )
                    .optional()?
                    && reset > now()
                {
                    return Ok((reset, used));
                }
            }
            Ok((tomorrow(c)?, 0))
        })?;
        self.owner
            .set((storage, work))
            .unwrap_or_else(|_| unreachable!());
        *self.state.lock().expect("daily budget") = State {
            reset,
            used,
            prepaid: used,
            ..Default::default()
        };
        Ok(())
    }

    pub(super) fn configure(&self, limit: u32, extra_until: u64) -> bool {
        let mut s = self.state.lock().expect("daily budget");
        if (s.limit_mib, s.extra_until) == (limit, extra_until) {
            return false;
        }
        s.limit_mib = limit;
        s.extra_until = extra_until;
        self.changed.notify_one();
        true
    }

    pub(super) fn status(&self) -> Snapshot {
        let s = self.state.lock().expect("daily budget");
        let time = now();
        Snapshot {
            limit_mib: s.limit_mib,
            extra_until: s.extra_until,
            limit: s.limit(),
            used: if time < s.reset { s.used } else { 0 },
            reset: s.reset,
            exhausted: s.exhausted(time),
        }
    }

    // At most one admitted writer. Never hold the budget lock across SQL or
    // while re-evaluating channel permissions. A failed write grants no credit.
    fn refill(self: &Arc<Self>, s: &mut State, need: u64) -> bool {
        if s.writing {
            return true;
        }
        let Some((storage, work)) = self.owner.get() else {
            return false;
        };
        if now() < s.retry_after || tokio::runtime::Handle::try_current().is_err() {
            return false;
        }
        let Some(permit) = work.admit() else {
            return false;
        };
        let storage = storage.clone();
        let budget = self.clone();
        let rollover = now() >= s.reset;
        let reset = s.reset;
        let target = if rollover {
            0
        } else {
            need.saturating_add(MIB).min(s.limit())
        };
        s.writing = true;
        drop(permit.spawn_blocking(move || {
            let result = if rollover {
                storage.database().read(tomorrow)
            } else {
                save(&storage, reset, target).map(|_| reset)
            };
            drop(storage);
            let mut state = budget.state.lock().expect("daily budget");
            state.writing = false;
            match result {
                Ok(_) if !rollover => state.prepaid = target,
                Ok(next) if next > now() => {
                    state.reset = next;
                    state.used = 0;
                    state.pending = 0;
                    state.prepaid = 0;
                    budget.changed.notify_one();
                }
                _ => state.retry_after = now() + 5,
            }
            budget.ready.notify_waiters();
        }));
        true
    }

    // None means a writer will wake waiters. Err is a definitive refusal.
    fn attempt(self: &Arc<Self>, bytes: u64) -> Option<Result<Permit, ()>> {
        let mut s = self.state.lock().expect("daily budget");
        if s.limit_mib == 0 {
            return Some(Ok(Permit::default()));
        }
        if now() >= s.reset {
            return if self.refill(&mut s, 0) {
                None
            } else {
                Some(Err(()))
            };
        }
        let total = s.used.saturating_add(s.pending).saturating_add(bytes);
        if total > s.limit() {
            return Some(Err(()));
        }
        if total > s.prepaid {
            return if self.refill(&mut s, total) {
                None
            } else {
                Some(Err(()))
            };
        }
        s.pending += bytes;
        if bytes > 0 && s.prepaid < s.limit() && s.prepaid - total < MIB / 8 {
            self.refill(&mut s, total);
        }
        Some(Ok(Permit {
            budget: Some(self.clone()),
            reset: s.reset,
            bytes,
        }))
    }

    pub(crate) fn datagram(self: &Arc<Self>, bytes: usize) -> Option<Permit> {
        self.attempt(bytes as u64)?.ok()
    }
    pub(crate) async fn reserve(self: &Arc<Self>, bytes: u64) -> Option<Permit> {
        loop {
            let ready = self.ready.notified();
            tokio::pin!(ready);
            ready.as_mut().enable();
            if let Some(result) = self.attempt(bytes) {
                return result.ok();
            }
            ready.await;
        }
    }
}

// On orderly retirement the final owner returns unused prepaid credit. On an
// abrupt exit the durable high-water mark remains, never granting it twice.
impl Drop for Budget {
    fn drop(&mut self) {
        let s = self.state.get_mut().expect("daily budget");
        if s.prepaid > s.used
            && let Some((storage, _)) = self.owner.get()
        {
            let _ = save(storage, s.reset, s.used);
        }
    }
}

#[derive(Default)]
pub(crate) struct Permit {
    budget: Option<Arc<Budget>>,
    reset: u64,
    bytes: u64,
}
impl Permit {
    pub(crate) fn sent(mut self) {
        self.finish(true);
    }
    fn finish(&mut self, success: bool) {
        let Some(budget) = self.budget.take() else {
            return;
        };
        let mut s = budget.state.lock().expect("daily budget");
        if self.reset != s.reset {
            return;
        }
        s.pending -= self.bytes;
        if success {
            s.used += self.bytes;
            if s.exhausted(now()) {
                budget.changed.notify_one();
            }
        }
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.finish(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
        node::{NetworkAssistance, test_support::node_with_files},
    };

    #[tokio::test]
    async fn daily_credit_is_shared_refunded_and_restored_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let secret = DeviceIdentity::generate().secret_bytes();
        let account = Account::generate().secret_bytes();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            1,
        );
        let policy = NetworkAssistance {
            daily_limit_mib: 1,
            ..Default::default()
        };
        let open = || {
            let node = node_with_files(
                dir.path(),
                DeviceIdentity::from_secret_bytes(secret.0, secret.1),
                Account::from_secret_bytes(account),
                &proof,
            )
            .0;
            node.set_network_assistance(policy);
            node
        };
        let node = open();
        let b = &node.assistance_activity.budget;
        let (one, two) = tokio::join!(b.reserve(MIB - 100), b.reserve(MIB - 100));
        assert_ne!(one.is_some(), two.is_some());
        assert!(b.datagram(101).is_none());
        drop(one.or(two));
        assert_eq!(node.assistance_status().daily_used, 0);
        b.reserve(MIB - 100).await.unwrap().sent();
        assert!(b.reserve(101).await.is_none());
        b.datagram(50).unwrap().sent();
        let charged = node
            .storage
            .database()
            .read(|c| {
                Ok(
                    c.query_row("SELECT charged FROM assistance_daily", [], |r| {
                        unsigned(r, 0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(charged, MIB);
        node.close_profile().unwrap();
        let node = open();
        assert_eq!(node.assistance_status().daily_used, MIB - 50);
        let b = &node.assistance_activity.budget;
        b.reserve(50).await.unwrap().sent();
        assert!(!node.network_assistance().enabled);
        assert!(node.network_assistance().receive_files);
        assert!(b.reserve(1).await.is_none());
        node.toggle_assistance_pause();
        node.set_network_assistance(NetworkAssistance {
            daily_extra_until: node.assistance_status().daily_reset,
            ..policy
        });
        assert!(!node.network_assistance().enabled);
        node.toggle_assistance_pause();
        assert!(node.network_assistance().enabled);
        assert_eq!(node.assistance_status().daily_limit, MIB + EXTRA);
        node.set_network_assistance(Default::default());
        assert!(b.reserve(2 * MIB).await.is_some());
        node.set_network_assistance(policy);
        assert!(!node.network_assistance().enabled);
        // Emulate crossing local midnight while asleep, with no tray task running.
        b.state.lock().unwrap().reset = 1;
        assert!(node.network_assistance().enabled);
        b.reserve(20).await.unwrap().sent();
        assert_eq!(node.assistance_status().daily_used, 20);
        assert!(node.assistance_status().daily_reset > now());
    }

    #[tokio::test]
    async fn no_durable_credit_fails_closed_and_old_permits_cannot_charge_tomorrow() {
        let b = Arc::new(Budget::default());
        b.configure(1, 0);
        assert!(b.reserve(1).await.is_none());
        let reset = now() + 60;
        *b.state.lock().unwrap() = State {
            limit_mib: 1,
            reset,
            prepaid: MIB,
            extra_until: reset,
            ..Default::default()
        };
        let old = b.reserve(42).await.unwrap();
        *b.state.lock().unwrap() = State {
            limit_mib: 1,
            reset: reset + 1,
            prepaid: MIB,
            extra_until: reset,
            ..Default::default()
        };
        old.sent();
        assert_eq!(b.status().used, 0);
        assert!(b.reserve(MIB + 1).await.is_none());
        for _ in 0..2 {
            b.reserve(MIB / 2).await.unwrap().sent();
        }
        assert!(b.datagram(1).is_none());
    }
}
