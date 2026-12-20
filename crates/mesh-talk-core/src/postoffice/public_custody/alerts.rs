//! Device-scoped, coalesced activity hints in the encrypted relay profile.
use super::*;
use mesh_talk_protocol::mailbox::browser::alert_retry_ms;
use mesh_talk_protocol::mailbox::browser::mobile_record_limit;
use rusqlite::Connection;

type Key = [u8; 32];

// A fifth send always retires the deadline. With a non-null due time the
// otherwise unused value 5 encodes the snapshot's -1 (unsent test), keeping
// the existing encrypted table and its 0..=5 constraint intact.
pub(super) const UNSENT_TEST: u32 = 5;
#[derive(Clone, Copy)]
pub struct AlertId {
    pub account: Key,
    pub device: Key,
    pub mailbox: Key,
}

#[derive(Clone, Copy)]
pub enum Change<'a> {
    Subscribe {
        provider: &'a str,
        subscription: &'a str,
        token: &'a str,
    },
    Test,
    Unsubscribe,
}

pub struct PendingAlert {
    pub id: AlertId,
    pub subscription: String,
    pub token: String,
    pub revision: String,
    attempts: u32,
}

pub(super) fn create_tables(db: &Connection) -> Result<(), LogError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS public_alerts(
        account BLOB NOT NULL CHECK(length(account)=32),
        device BLOB NOT NULL CHECK(length(device)=32),
        mailbox BLOB NOT NULL CHECK(length(mailbox)=32),
        origin TEXT NOT NULL, provider TEXT NOT NULL,
        subscription TEXT NOT NULL CHECK(length(subscription) BETWEEN 1 AND 8192),
        token TEXT NOT NULL CHECK(length(token)=32),
        due INTEGER, attempts INTEGER NOT NULL CHECK(attempts BETWEEN 0 AND 5),
        revision TEXT NOT NULL,
        PRIMARY KEY(account,device,mailbox)
    ) STRICT, WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS public_alerts_due ON public_alerts(due) WHERE due IS NOT NULL;
    CREATE INDEX IF NOT EXISTS public_alerts_box ON public_alerts(account,mailbox);",
    )?;
    Ok(())
}

pub(super) fn enqueue(
    db: &Connection,
    account: &Key,
    mailbox: &Key,
    sender: &Key,
    now: i64,
) -> Result<bool, LogError> {
    Ok(db.execute(
        "UPDATE public_alerts SET due=COALESCE(due,?4),attempts=0,revision=hex(randomblob(16))
        WHERE account=?1 AND mailbox=?2 AND device<>?3",
        params![account, mailbox, sender, now + 1500],
    )? > 0)
}

impl PublicCustody {
    pub fn check_alert_provider(
        &self,
        accepts: impl Fn(&str) -> bool,
        provider: &str,
    ) -> Result<(), LogError> {
        self.profile.database().read(|db| {
            let mut statement = db.prepare("SELECT origin,provider FROM public_alerts")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                if !accepts(
                    row.get_ref(0)?
                        .as_str()
                        .map_err(|_| LogError::RelayMailboxUnavailable)?,
                ) || row.get_ref(1)?.as_str().ok() != Some(provider)
                {
                    return Err(LogError::RelayMailboxUnavailable);
                }
            }
            Ok(())
        })
    }

    pub fn alert_enabled(&self, id: AlertId, origin: &str) -> Result<bool, LogError> {
        self.profile.database().read(|db| {
            let saved = db.query_row(
                "SELECT origin FROM public_alerts WHERE account=?1 AND device=?2 AND mailbox=?3",
                params![id.account,id.device,id.mailbox], |r| r.get::<_, String>(0),
            ).optional()?;
            match saved {
                Some(owner) if owner != origin => Err(LogError::RelayMailboxUnavailable),
                _ => Ok(saved.is_some()),
            }
        })
    }

    /// Commit the assertion counter and its exact operation together.
    pub fn change_alert(
        &self,
        id: AlertId,
        origin: &str,
        credential: Option<(&str, &str)>,
        change: Change<'_>,
    ) -> Result<bool, LogError> {
        let now = sql_timestamp(super::super::plain_custody::unix_ms())?;
        let test = matches!(change, Change::Test);
        let applied=self.profile.database().transaction(|db|{
            let AlertId{account,device,mailbox}=id;
            if db.query_row("SELECT EXISTS(SELECT 1 FROM public_denials WHERE account=?1 AND device=?2)",
                params![account,device],|r|r.get::<_,bool>(0))? {
                return Err(LogError::RelayMailboxUnavailable);
            }
            if db.query_row("SELECT EXISTS(SELECT 1 FROM public_alerts WHERE account=?1 AND device=?2 AND mailbox=?3 AND origin<>?4)",
                params![account,device,mailbox,origin],|r|r.get::<_,bool>(0))? {
                return Err(LogError::RelayMailboxUnavailable);
            }
            if let Some((old,new))=credential {
                if db.execute("UPDATE public_passkeys SET credential=?5 WHERE account=?1 AND device=?2 AND origin=?3 AND credential=?4",
                    params![account,device,origin,old,new])?!=1 {return Err(LogError::RelayMailboxUnavailable);}
            } else if !matches!(change,Change::Unsubscribe) && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM public_passkeys WHERE account=?1 AND device=?2)",params![account,device],|r|r.get::<_,bool>(0))? {
                return Err(LogError::RelayMailboxUnavailable);
            }
            match change {
                Change::Subscribe{provider,subscription,token}=>{
                    db.execute("INSERT OR REPLACE INTO public_alerts VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,0,hex(randomblob(16)))",
                        params![account,device,mailbox,origin,provider,subscription,token])?;
                    if db.query_row("SELECT COUNT(*) FROM public_alerts WHERE account=?1",[account],|r|r.get::<_,u32>(0))? > mobile_record_limit() {
                        return Err(LogError::RelayCapacityUnavailable);
                    }
                }
                Change::Unsubscribe=>{db.execute("DELETE FROM public_alerts WHERE account=?1 AND device=?2 AND mailbox=?3",
                    params![account,device,mailbox])?;}
                Change::Test => {
                    if db.execute("UPDATE public_alerts SET due=?4,attempts=?5,revision=hex(randomblob(16))
                        WHERE account=?1 AND device=?2 AND mailbox=?3 AND due IS NULL",
                        params![account,device,mailbox,now,UNSENT_TEST])? == 0 {
                        // A queued alert already covers this request. Preserve
                        // its deadline, revision and remaining retry budget.
                        return Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM public_alerts
                            WHERE account=?1 AND device=?2 AND mailbox=?3)",
                            params![account,device,mailbox], |r| r.get(0))?);
                    }
                }
            }
            Ok(true)
        })?;
        if test && applied {
            self.alert_wake.notify_one();
        }
        Ok(applied)
    }

    pub async fn alert_changed(&self) {
        self.alert_wake.notified().await;
    }

    pub fn pending_alerts(&self, now: i64) -> Result<(Vec<PendingAlert>, Option<u64>), LogError> {
        self.profile.database().read(|db| {
            let mut statement = db.prepare(
                "SELECT account,device,mailbox,subscription,token,attempts,revision,due
                FROM public_alerts WHERE due IS NOT NULL ORDER BY due LIMIT 4",
            )?;
            let mut rows = statement.query([])?;
            let mut alerts = Vec::new();
            while let Some(row) = rows.next()? {
                let due: i64 = row.get(7)?;
                if due > now {
                    return Ok((alerts, Some((due - now) as u64)));
                }
                alerts.push(PendingAlert {
                    id: AlertId {
                        account: row.get(0)?,
                        device: row.get(1)?,
                        mailbox: row.get(2)?,
                    },
                    subscription: row.get(3)?,
                    token: row.get(4)?,
                    attempts: match row.get(5)? {
                        UNSENT_TEST => 0,
                        attempts => attempts,
                    },
                    revision: row.get(6)?,
                });
            }
            Ok((alerts, None))
        })
    }

    pub fn alert_current(&self, item: &PendingAlert) -> Result<bool, LogError> {
        let id = item.id;
        self.profile.database().read(|db| Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM public_alerts WHERE account=?1 AND device=?2 AND mailbox=?3 AND revision=?4 AND due IS NOT NULL)",
            params![id.account,id.device,id.mailbox,item.revision], |r|r.get(0))?))
    }

    pub fn finish_alert(&self, item: &PendingAlert, status: u16, now: i64) -> Result<(), LogError> {
        let id = item.id;
        let retry = alert_retry_ms(status, item.attempts);
        self.profile.database().transaction(|db|{
            if retry.is_none() {
                db.execute("DELETE FROM public_alerts WHERE account=?1 AND device=?2 AND mailbox=?3 AND revision=?4",
                    params![id.account,id.device,id.mailbox,item.revision])?;
            } else {
                let due = retry.filter(|&ms| ms > 0).map(|ms| now.saturating_add(i64::from(ms)));
                db.execute("UPDATE public_alerts SET due=?5,attempts=?6 WHERE account=?1 AND device=?2 AND mailbox=?3 AND revision=?4 AND due IS NOT NULL",
                    params![id.account,id.device,id.mailbox,item.revision,due,item.attempts+1])?;
            }
            Ok(())
        })
    }
}
