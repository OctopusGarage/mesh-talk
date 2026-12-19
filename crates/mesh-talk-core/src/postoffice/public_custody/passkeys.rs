//! Server-side WebAuthn records, separate from device enrollment and local unlock.
use super::*;
use mesh_talk_protocol::mailbox::browser::mobile_record_limit;

type Key = [u8; 32];

pub(super) fn create_tables(db: &rusqlite::Connection) -> Result<(), LogError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS public_passkeys(
            account BLOB NOT NULL CHECK(length(account)=32),
            device BLOB NOT NULL CHECK(length(device)=32),
            origin TEXT NOT NULL,
            credential TEXT NOT NULL CHECK(length(credential) BETWEEN 1 AND 32768),
            PRIMARY KEY(account,device)
        ) STRICT, WITHOUT ROWID;",
    )?;
    Ok(())
}

impl PublicCustody {
    pub fn passkey(
        &self,
        account: &Key,
        device: &Key,
        origin: &str,
    ) -> Result<Option<String>, LogError> {
        self.profile.database().read(|db| {
            let saved = db
                .query_row(
                    "SELECT origin,credential FROM public_passkeys WHERE account=?1 AND device=?2",
                    params![account, device],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?;
            match saved {
                Some((rp, _)) if rp != origin => Err(LogError::RelayMailboxUnavailable),
                _ => Ok(saved.map(|(_, key)| key)),
            }
        })
    }

    /// The caller rechecks the live grant under the denial writer after verification.
    pub fn register_passkey(
        &self,
        account: &Key,
        device: &Key,
        origin: &str,
        credential: &str,
    ) -> Result<(), LogError> {
        self.profile.database().transaction(|db| {
            let inserted = db.execute(
                "INSERT INTO public_passkeys SELECT ?1,?2,?3,?4
                 WHERE NOT EXISTS(SELECT 1 FROM public_denials WHERE account=?1 AND device=?2)
                 ON CONFLICT(account,device) DO NOTHING",
                params![account, device, origin, credential],
            )?;
            if inserted != 1 {
                return Err(LogError::RelayMailboxUnavailable);
            }
            if db.query_row(
                "SELECT COUNT(*) FROM public_passkeys WHERE account=?1",
                [account],
                |r| r.get::<_, u32>(0),
            )? > mobile_record_limit()
            {
                return Err(LogError::RelayCapacityUnavailable);
            }
            Ok(())
        })
    }

    pub fn remove_passkey(
        &self,
        account: &Key,
        device: &Key,
        origin: &str,
        expected: &str,
    ) -> Result<(), LogError> {
        self.profile.database().transaction(|db| {
            if db.execute("DELETE FROM public_passkeys WHERE account=?1 AND device=?2 AND origin=?3 AND credential=?4",params![account,device,origin,expected])? != 1 {
                return Err(LogError::RelayMailboxUnavailable);
            }
            Ok(())
        })
    }
}
