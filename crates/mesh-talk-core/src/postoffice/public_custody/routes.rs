//! Durable account inventory. Only authenticated phone activity renews a route.
use super::{PublicCustody, RETENTION_MS, sql_timestamp};
use crate::eventlog::LogError;
use mesh_talk_protocol::mailbox::browser::{PhoneRoute, phone_route};
use rusqlite::{Connection, OptionalExtension, params};

type Key = [u8; 32];
pub(super) use mesh_talk_protocol::mailbox::browser::account_route_limit;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Scoped,
    ScopedBridge(Key),
    AccountPhone,
    AccountBridge,
}

pub(super) fn create_tables(db: &Connection) -> Result<(), LogError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS public_routes(
        account BLOB NOT NULL CHECK(length(account)=32),
        mailbox BLOB NOT NULL CHECK(length(mailbox)=32),
        expires INTEGER NOT NULL CHECK(expires BETWEEN 1 AND 9007199254740991),
        PRIMARY KEY(account,mailbox)
    ) STRICT, WITHOUT ROWID;",
    )?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RouteState {
    Absent,
    Active,
    Added,
}

pub(super) fn authorize(
    db: &Connection,
    account: &Key,
    mailbox: &Key,
    access: Access,
    now: i64,
) -> Result<RouteState, LogError> {
    let prior: Option<i64> = db
        .prepare_cached("SELECT expires FROM public_routes WHERE account=?1 AND mailbox=?2")?
        .query_row(params![account, mailbox], |r| r.get(0))
        .optional()?;
    let active = prior.is_some_and(|expires| expires > now);
    // Scoped writers never renew a route, but an existing subscription
    // must still see new custody from these independent writers.
    if matches!(access, Access::Scoped | Access::ScopedBridge(_)) {
        return Ok(if active {
            RouteState::Active
        } else {
            RouteState::Absent
        });
    }
    if access == Access::AccountBridge {
        return active
            .then_some(RouteState::Active)
            .ok_or(LogError::RelayMailboxUnavailable);
    }
    let deadline = now
        .checked_add(RETENTION_MS)
        .ok_or(LogError::ClockExhausted)?;
    let mut action = phone_route(now, prior, None);
    if action == PhoneRoute::Keep {
        return Ok(RouteState::Active);
    }
    if action == PhoneRoute::CheckCapacity {
        db.execute(
            "DELETE FROM public_routes WHERE account=?1 AND expires<=?2",
            params![account, now],
        )?;
        let count: u32 = db.query_row(
            "SELECT COUNT(*) FROM public_routes WHERE account=?1",
            [account],
            |r| r.get(0),
        )?;
        action = phone_route(now, prior, Some(count));
        if action != PhoneRoute::Add {
            return Err(LogError::RelayCapacityUnavailable);
        }
    }
    db.execute(
        "INSERT OR REPLACE INTO public_routes VALUES(?1,?2,?3)",
        params![account, mailbox, deadline],
    )?;
    Ok(if action == PhoneRoute::Add {
        RouteState::Added
    } else {
        RouteState::Active
    })
}

impl PublicCustody {
    pub fn phone_present(&self, account: &Key, mailbox: &Key) -> Result<bool, LogError> {
        self.profile.database().transaction(|db| {
            authorize(
                db,
                account,
                mailbox,
                Access::AccountPhone,
                sql_timestamp(super::super::plain_custody::unix_ms())?,
            )
            .map(|state| state == RouteState::Added)
        })
    }

    pub fn inventory(&self, account: &Key) -> Result<Vec<Key>, LogError> {
        self.profile.database().read(|db| {
            let now = sql_timestamp(super::super::plain_custody::unix_ms())?;
            let mut stmt = db.prepare_cached(
                "SELECT mailbox FROM public_routes
                 WHERE account=?1 AND expires>?2 ORDER BY expires DESC,mailbox",
            )?;
            Ok(stmt
                .query_map(params![account, now], |r| r.get(0))?
                .collect::<Result<_, _>>()?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authority_expires_without_bridge_renewal_and_capacity_is_reclaimed() {
        let db = Connection::open_in_memory().unwrap();
        create_tables(&db).unwrap();
        let phone = Access::AccountPhone;
        let bridge = Access::AccountBridge;
        let a = &[1; 32];
        let b = &[2; 32];
        for i in 0..account_route_limit() {
            authorize(&db, a, &[i as u8; 32], phone, 1).unwrap();
        }
        let extra = &std::array::from_fn(|i| i as u8);
        assert!(matches!(
            authorize(&db, a, extra, phone, 2),
            Err(LogError::RelayCapacityUnavailable)
        ));
        authorize(&db, b, extra, phone, 2).unwrap();
        assert!(authorize(&db, a, extra, bridge, 2).is_err());
        authorize(&db, a, a, phone, 3000).unwrap();
        authorize(&db, a, b, phone, 3_600_002).unwrap();
        assert_eq!(
            authorize(&db, a, a, Access::Scoped, RETENTION_MS).unwrap(),
            RouteState::Active
        );
        assert_eq!(
            authorize(&db, a, a, Access::Scoped, RETENTION_MS + 1).unwrap(),
            RouteState::Absent
        );
        authorize(&db, a, a, bridge, RETENTION_MS).unwrap();
        assert!(authorize(&db, a, a, bridge, RETENTION_MS + 1).is_err());
        authorize(&db, a, extra, phone, RETENTION_MS + 1).unwrap();
        authorize(&db, a, b, bridge, RETENTION_MS + 1).unwrap();
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM public_routes", [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            3
        );
    }
}
