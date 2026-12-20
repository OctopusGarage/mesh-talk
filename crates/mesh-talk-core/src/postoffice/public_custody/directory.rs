//! Sealed phone contact lists. Only the owning installation can decrypt a list.
use super::PublicCustody;
use crate::eventlog::LogError;
use mesh_talk_protocol::mailbox::browser::{directory_entry_allowed, directory_max_rows};
use rusqlite::{Connection, OptionalExtension, params};

type Key = [u8; 32];

pub struct DirectoryEntry {
    pub device: Key,
    pub mailbox: Key,
    pub revision: u64,
    pub data: String,
}

impl DirectoryEntry {
    pub fn valid(&self) -> bool {
        self.mailbox.starts_with(b"MTF3")
            && directory_entry_allowed(
                self.revision,
                Some(u32::try_from(self.data.len()).unwrap_or(u32::MAX)),
            )
    }
}

pub(super) fn create_tables(db: &Connection) -> Result<(), LogError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS public_directory(
            account BLOB NOT NULL CHECK(length(account)=32),
            device BLOB NOT NULL CHECK(length(device)=32),
            mailbox BLOB NOT NULL CHECK(length(mailbox)=32),
            revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
            data TEXT NOT NULL,
            PRIMARY KEY(account,device,mailbox)
        ) STRICT, WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS public_denials(
            account BLOB NOT NULL CHECK(length(account)=32),
            device BLOB NOT NULL CHECK(length(device)=32),
            PRIMARY KEY(account,device)
        ) STRICT, WITHOUT ROWID;",
    )?;
    Ok(())
}

impl PublicCustody {
    /// The HTTP owner holds the denial writer through the lookup or commit.
    pub fn directory_exchange(
        &self,
        account: &Key,
        device: &Key,
        mailbox: &Key,
        revision: u64,
        data: Option<&str>,
    ) -> Result<(u64, Option<String>), LogError> {
        if !mailbox.starts_with(b"MTF3")
            || !directory_entry_allowed(
                revision,
                data.map(|v| u32::try_from(v.len()).unwrap_or(u32::MAX)),
            )
        {
            return Err(LogError::AdmissionRejected("invalid contact list".into()));
        }
        let read = |db: &Connection| -> Result<(u64, Option<String>), LogError> {
            Ok(db
                .query_row(
                    "SELECT revision, CASE WHEN revision>?4 THEN data END FROM public_directory
                 WHERE account=?1 AND device=?2 AND mailbox=?3",
                    params![account, device, mailbox, revision as i64],
                    |row| Ok((row.get::<_, i64>(0)? as u64, row.get(1)?)),
                )
                .optional()?
                .unwrap_or_default())
        };
        let Some(data) = data else {
            return self.profile.database().read(read);
        };
        self.profile.database().transaction(|db| {
            let current = read(db)?;
            if current.0 >= revision {
                return Ok(current);
            }
            if current.0 == 0 && db.query_row(
                "SELECT COUNT(*) FROM public_directory WHERE account=?1",
                [account],
                |row| row.get::<_, u32>(0),
            )? >= directory_max_rows() {
                return Err(LogError::RelayCapacityUnavailable);
            }
            db.execute(
                "INSERT INTO public_directory VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(account,device,mailbox) DO UPDATE SET revision=excluded.revision,data=excluded.data",
                params![account, device, mailbox, revision as i64, data],
            )?;
            Ok((revision, None))
        })
    }

    pub fn device_denials(&self) -> Result<Vec<(Key, Key)>, LogError> {
        self.profile.database().read(|db| {
            let mut statement = db.prepare("SELECT account,device FROM public_denials")?;
            Ok(statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?)
        })
    }

    pub fn deny_device(&self, account: &Key, device: &Key) -> Result<(), LogError> {
        self.profile.database().transaction(|db| {
            db.execute(
                "INSERT OR IGNORE INTO public_denials VALUES(?1,?2)",
                params![account, device],
            )?;
            if db.query_row("SELECT COUNT(*) FROM public_denials", [], |row| {
                row.get::<_, u32>(0)
            })? > 256
            {
                return Err(LogError::RelayCapacityUnavailable);
            }
            db.execute(
                "DELETE FROM public_directory WHERE account=?1 AND device=?2",
                params![account, device],
            )?;
            db.execute(
                "DELETE FROM public_alerts WHERE account=?1 AND device=?2",
                params![account, device],
            )?;
            db.execute(
                "DELETE FROM public_passkeys WHERE account=?1 AND device=?2",
                params![account, device],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        identity::device::DeviceIdentity, postoffice::IndexedPostOffice,
        storage::profile::ProfileStorageLease,
    };

    #[test]
    fn directory_budget_is_scoped_and_revocation_reclaims_only_the_denied_device() {
        let root = tempfile::tempdir().unwrap();
        let (ed, x) = DeviceIdentity::generate().secret_bytes();
        let open = || {
            IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "test-password",
                DeviceIdentity::from_secret_bytes(ed, x),
            )
            .unwrap()
        };
        let mut store = open();
        let public = store.enable_public_custody().unwrap();
        let account = [1; 32];
        let other = [2; 32];
        let mut mailbox = [0; 32];
        mailbox[..4].copy_from_slice(b"MTF3");
        let device = [0; 32];
        let boundary = "z".repeat(120 * 1024);
        let changes = public.subscribe_changes();
        assert!(
            public
                .directory_exchange(&account, &device, &mailbox, 0, Some("bad"))
                .is_err()
        );
        assert!(
            public
                .directory_exchange(
                    &account,
                    &device,
                    &mailbox,
                    1,
                    Some(&(boundary.clone() + "!"))
                )
                .is_err()
        );
        for i in 0..64 {
            public
                .directory_exchange(&account, &[i; 32], &mailbox, 1, Some("initial"))
                .unwrap();
        }
        assert!(matches!(
            public.directory_exchange(&account, &[64; 32], &mailbox, 1, Some("extra")),
            Err(LogError::RelayCapacityUnavailable)
        ));
        public
            .directory_exchange(&other, &device, &mailbox, 1, Some("other"))
            .unwrap();
        assert_eq!(
            public
                .directory_exchange(&account, &device, &mailbox, 2, Some(&boundary))
                .unwrap(),
            (2, None)
        );
        assert_eq!(
            public
                .directory_exchange(&account, &device, &mailbox, 1, Some("stale"))
                .unwrap(),
            (2, Some(boundary))
        );
        let origin = "https://example.org";
        public
            .register_passkey(&account, &device, origin, "first")
            .unwrap();
        public
            .register_passkey(&other, &device, origin, "second")
            .unwrap();
        assert!(
            public
                .register_passkey(&account, &device, origin, "overwrite")
                .is_err()
        );
        assert!(
            public
                .remove_passkey(&account, &device, origin, "stale")
                .is_err()
        );
        assert!(
            public
                .passkey(&account, &device, "https://other.org")
                .is_err()
        );
        assert!(!changes.has_changed().unwrap());
        drop(public);
        drop(store);
        let store = open();
        assert!(
            store
                .restore_public_account(
                    account,
                    "https://example.org",
                    0,
                    Default::default(),
                    Default::default()
                )
                .is_err()
        );
        let mut store = open();
        let public = store.enable_public_custody().unwrap();
        assert_eq!(
            public
                .directory_exchange(&account, &device, &mailbox, 2, None)
                .unwrap(),
            (2, None)
        );
        assert_eq!(
            public
                .passkey(&account, &device, origin)
                .unwrap()
                .as_deref(),
            Some("first")
        );
        public.deny_device(&account, &device).unwrap();
        assert!(
            public
                .register_passkey(&account, &device, origin, "late")
                .is_err()
        );
        drop(public);
        drop(store);
        let mut store = open();
        let public = store.enable_public_custody().unwrap();
        assert!(public.passkey(&account, &device, origin).unwrap().is_none());
        assert_eq!(
            public.passkey(&other, &device, origin).unwrap().as_deref(),
            Some("second")
        );
        assert_eq!(public.device_denials().unwrap(), vec![(account, device)]);
        assert_eq!(
            public
                .directory_exchange(&account, &device, &mailbox, 0, None)
                .unwrap(),
            (0, None)
        );
        assert_eq!(
            public
                .directory_exchange(&other, &device, &mailbox, 0, None)
                .unwrap(),
            (1, Some("other".into()))
        );
        public
            .directory_exchange(&account, &[64; 32], &mailbox, 1, Some("new"))
            .unwrap();
    }
}
