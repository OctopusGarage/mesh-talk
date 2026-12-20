//! One offline write under the relay profile lease. Never merge two writers.
use super::{MAX_WIRE_CURSOR, PublicCustody, directory::DirectoryEntry};
use crate::{eventlog::LogError, postoffice::IndexedPostOffice};
use mesh_talk_protocol::mailbox::browser::{
    mobile_record_limit, public_custody_allows, verify_envelope,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};

type Key = [u8; 32];

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    pub disabled: bool,
    pub account_access: bool,
    pub account_bridges: Vec<Key>,
    pub revoked: Vec<Key>,
    pub grants: Vec<(Key, Key)>,
    pub bridges: Vec<(Key, Key)>,
    pub paired_access: Vec<(Key, Key)>,
}

#[derive(Default)]
pub struct RetainedRows {
    pub alerts: Vec<RetainedAlert>,
    pub passkeys: Vec<(Key, String, webauthn_rs::prelude::Passkey)>,
    pub mail: Vec<RetainedMail>,
    pub directory: Vec<DirectoryEntry>,
    pub routes: Vec<(Key, u64)>,
}

pub struct RetainedAlert {
    pub origin: String,
    pub device: Key,
    pub mailbox: Key,
    pub provider: String,
    pub subscription: String,
    pub token: String,
    pub due: Option<i64>,
    pub attempts: i32,
    pub revision: String,
}

pub struct RetainedMail {
    pub cursor: u64,
    pub mailbox: Key,
    pub wire: Vec<u8>,
    pub expires: u64,
}

fn rejected() -> LogError {
    LogError::AdmissionRejected("invalid or occupied public custody destination".into())
}

impl IndexedPostOffice {
    /// Consume the sole offline store before any HTTP or maintenance owner starts.
    /// The operator verifies the source signature, account, identity and origin.
    pub fn restore_public_account(
        self,
        account: Key,
        origin: &str,
        high_water: u64,
        policy: Authority,
        rows: RetainedRows,
    ) -> Result<(), LogError> {
        let origins = origin
            .parse::<crate::browser_gateway::PwaOrigins>()
            .map_err(|_| rejected())?;
        let trusted = |owner: &str| origins.iter_origins().any(|item| item == owner);
        let RetainedRows {
            alerts,
            passkeys,
            mail,
            directory,
            routes,
        } = rows;
        if std::sync::Arc::strong_count(&self.state) != 1
            || self
                .public_custody
                .as_ref()
                .is_some_and(|store| store.changes.sender_count() != 1)
            || high_water >= MAX_WIRE_CURSOR as u64
            || (policy.disabled
                && (policy.account_access
                    || !policy.account_bridges.is_empty()
                    || !policy.revoked.is_empty()
                    || !policy.grants.is_empty()
                    || !policy.bridges.is_empty()
                    || !policy.paired_access.is_empty()
                    || !alerts.is_empty()
                    || !passkeys.is_empty()
                    || !directory.is_empty()
                    || !routes.is_empty()))
            || alerts.len() > mobile_record_limit() as usize
            || alerts.iter().any(|row| {
                !trusted(&row.origin)
                    || policy.revoked.contains(&row.device)
                    || !row.mailbox.starts_with(b"MTF3")
                    || !(-1..=5).contains(&row.attempts)
                    || row.revision.is_empty()
                    || row.revision.len() > 64
                    || row
                        .due
                        .is_some_and(|due| due <= 0 || due > MAX_WIRE_CURSOR || row.attempts > 4)
            })
            || passkeys.len() > mobile_record_limit() as usize
            || passkeys
                .iter()
                .any(|(device, owner, _)| !trusted(owner) || policy.revoked.contains(device))
            || policy.account_bridges.len() > 4
            || routes.len() > super::routes::account_route_limit() as usize
            || routes.iter().any(|(key, expires)| {
                !key.starts_with(b"MTF3")
                    || key[4..] == [0; 28]
                    || !(1..=MAX_WIRE_CURSOR as u64).contains(expires)
            })
            || directory.len() > mesh_talk_protocol::mailbox::browser::directory_max_rows() as usize
            || directory
                .iter()
                .any(|row| !row.valid() || policy.revoked.contains(&row.device))
        {
            return Err(rejected());
        }
        let mut size = 0;
        for (index, row) in mail.iter().enumerate() {
            if row.cursor == 0
                || row.cursor > high_water
                || row.expires == 0
                || row.expires > MAX_WIRE_CURSOR as u64
                || row.wire.len() > 65519
                || !public_custody_allows(index as u32, size, row.wire.len() as u32)
                || !verify_envelope(&row.wire, &row.mailbox)
            {
                return Err(rejected());
            }
            size += row.wire.len() as u32;
        }
        let encoded = serde_json::to_vec(&policy).map_err(|_| rejected())?;
        if encoded.len() > 128 * 1024 {
            return Err(rejected());
        }
        let profile = self.state.profile();
        profile.database().transaction(|db| {
            PublicCustody::create_tables(db)?;
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS public_custody_authority(
                    account BLOB PRIMARY KEY CHECK(length(account)=32),
                    origin TEXT NOT NULL,
                    policy BLOB NOT NULL CHECK(length(policy)<=131072)
                 ) STRICT, WITHOUT ROWID;",
            )?;
            // A deleted tail still owns a cursor. An empty imported account
            // still owns authority. Bound all startup policy reads together.
            let occupied: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM public_custody_cursor WHERE account=?1)
                 OR EXISTS(SELECT 1 FROM public_routes WHERE account=?1)
                 OR EXISTS(SELECT 1 FROM public_alerts WHERE account=?1)
                 OR EXISTS(SELECT 1 FROM public_passkeys WHERE account=?1)
                 OR EXISTS(SELECT 1 FROM public_directory WHERE account=?1)
                OR EXISTS(SELECT 1 FROM public_denials WHERE account=?1)
                OR EXISTS(SELECT 1 FROM public_custody_authority WHERE account=?1 OR origin<>?2)
                 OR (SELECT COALESCE(SUM(length(policy)),0) FROM public_custody_authority)+?3>131072",
                params![account.as_slice(), origin, encoded.len() as i64],
                |row| row.get(0),
            )?;
            if occupied {
                return Err(rejected());
            }
            db.execute(
                "INSERT INTO public_custody_authority VALUES(?1,?2,?3)",
                params![account.as_slice(), origin, encoded],
            )?;
            for (mailbox,expires) in routes {
                db.execute("INSERT INTO public_routes VALUES(?1,?2,?3)",params![account,mailbox,expires as i64])?;
            }
            if let Some(first) = alerts.first() {
                if alerts.iter().any(|row| row.provider != first.provider) {
                    return Err(rejected());
                }
                let mut existing = db.prepare("SELECT provider,origin FROM public_alerts")?;
                let mut current = existing.query([])?;
                while let Some(row) = current.next()? {
                    if row.get_ref(0)?.as_str().ok() != Some(first.provider.as_str())
                        || !row.get_ref(1)?.as_str().ok().is_some_and(trusted)
                    {
                        return Err(rejected());
                    }
                }
            }
            for row in alerts {
                let attempts = if row.due.is_some() && row.attempts == -1 {
                    super::alerts::UNSENT_TEST
                } else {
                    row.attempts.max(0) as u32
                };
                db.execute("INSERT INTO public_alerts VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![account,row.device,row.mailbox,row.origin,row.provider,row.subscription,row.token,row.due,attempts,row.revision])?;
            }
            for (device,owner,key) in passkeys {
                let credential = serde_json::to_string(&key).map_err(|_| rejected())?;
                db.execute("INSERT INTO public_passkeys(account,device,origin,credential) VALUES(?1,?2,?3,?4)",
                    params![account,device,owner,credential])?;
            }
            for row in directory {
                db.execute("INSERT INTO public_directory VALUES(?1,?2,?3,?4,?5)",
                    params![account,row.device,row.mailbox,row.revision as i64,row.data])?;
            }
            if high_water > 0 {
                db.execute(
                    "INSERT INTO public_custody_cursor VALUES(?1,?2)",
                    params![account.as_slice(), high_water as i64],
                )?;
            }
            let mut insert = db.prepare(
                "INSERT INTO public_custody_mail(account,mailbox,id,cursor,expires,wire)
                 VALUES(?1,?2,?3,?4,?5,?6)",
            )?;
            for row in mail {
                insert.execute(params![
                    account.as_slice(),
                    row.mailbox.as_slice(),
                    &row.wire[..32],
                    row.cursor as i64,
                    row.expires as i64,
                    row.wire,
                ])?;
            }
            Ok(())
        })
    }

    pub fn restored_authorities(&self, origin: &str) -> Result<Vec<(Key, Authority)>, LogError> {
        if self.public_custody.is_none() {
            return Ok(Vec::new());
        }
        self.state.profile().database().read(|db| {
            let mut result = Vec::new();
            if !db.table_exists(None, "public_custody_authority")? {
                return Ok(result);
            }
            let mut statement =
                db.prepare("SELECT account,origin,policy FROM public_custody_authority")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                if row.get_ref(1)?.as_str().ok() != Some(origin) {
                    return Err(rejected());
                }
                let encoded: Vec<u8> = row.get(2)?;
                result.push((
                    row.get(0)?,
                    serde_json::from_slice(&encoded).map_err(|_| rejected())?,
                ));
            }
            Ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::Access;
    use super::*;
    use crate::{
        eventlog::{ConversationId, Event, EventKind},
        identity::device::DeviceIdentity,
        postoffice::opaque::RelayMailbox,
        storage::profile::ProfileStorageLease,
    };

    #[test]
    fn unsent_alert_test_survives_snapshot_and_read_until_first_attempt() {
        let root = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let open = || {
            IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "test-password",
                &identity,
            )
            .unwrap()
        };
        let account = [1; 32];
        let device = [2; 32];
        let mut mailbox = [3; 32];
        mailbox[..4].copy_from_slice(b"MTF3");
        let origin = "https://example.org,https://preview.example.org";
        let rows = RetainedRows {
            alerts: vec![RetainedAlert {
                origin: "https://preview.example.org".into(),
                device,
                mailbox,
                provider: "provider".into(),
                subscription: "{}".into(),
                token: "ab".repeat(16),
                due: Some(100),
                attempts: -1,
                revision: "pending".into(),
            }],
            ..Default::default()
        };
        open()
            .restore_public_account(
                account,
                origin,
                0,
                Authority {
                    grants: vec![(device, mailbox)],
                    ..Default::default()
                },
                rows,
            )
            .unwrap();
        // An existing alert can belong to any member of the same ordered list.
        let (_, mut second) = open().export_public_rows(&account, origin).unwrap();
        second.alerts[0].origin = "https://example.org".into();
        second.alerts[0].due = None;
        second.alerts[0].attempts = 0;
        open()
            .restore_public_account(
                [4; 32],
                origin,
                0,
                Authority {
                    grants: vec![(device, mailbox)],
                    ..Default::default()
                },
                second,
            )
            .unwrap();
        let store = open();
        let db = store.existing_public_custody().unwrap();
        let read = || {
            db.read_page(&account, &mailbox, 0, Access::Scoped, &device)
                .unwrap()
        };
        assert!(read().items.is_empty());
        let export = || {
            store
                .export_public_rows(&account, origin)
                .unwrap()
                .1
                .alerts
                .remove(0)
        };
        let test = export();
        assert_eq!(test.origin, "https://preview.example.org");
        assert!(
            store
                .export_public_rows(&account, "https://example.org")
                .is_err()
        );
        assert_eq!((test.due, test.attempts), (Some(100), -1));
        let pending = db.pending_alerts(100).unwrap().0.remove(0);
        db.finish_alert(&pending, 503, 100).unwrap();
        let retry = export();
        assert_eq!((retry.due, retry.attempts), (Some(5100), 1));
        assert!(read().items.is_empty());
        assert_eq!(export().due, None);
    }

    #[test]
    fn failed_import_rolls_back_policy_and_mail_and_preserves_deleted_tail() {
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
        let sender = DeviceIdentity::generate();
        let box_key =
            RelayMailbox::federated(&sender, &DeviceIdentity::generate().public()).unwrap();
        let row = |seq| {
            let event = box_key
                .wrap(&Event::new(
                    &sender,
                    ConversationId::new([8; 32]),
                    seq,
                    vec![],
                    seq,
                    seq,
                    EventKind::Message,
                    vec![0; 32],
                ))
                .unwrap();
            RetainedMail {
                cursor: 7,
                mailbox: *event.conversation_id.as_bytes(),
                wire: bincode::serialize(&event).unwrap(),
                expires: 4_000_000_000_000,
            }
        };
        let first = row(1);
        let next = row(2);
        let box_id = first.mailbox;
        let origin = "https://example.org";
        let account = [1; 32];
        // The second valid envelope violates the unique cursor after the first write.
        assert!(
            open()
                .restore_public_account(
                    account,
                    origin,
                    42,
                    Authority::default(),
                    RetainedRows {
                        alerts: vec![],
                        passkeys: vec![],
                        mail: vec![first, next],
                        routes: vec![(box_id, 1)],
                        directory: vec![DirectoryEntry {
                            device: [4; 32],
                            mailbox: box_id,
                            revision: 1,
                            data: "uncommitted".into()
                        }]
                    }
                )
                .is_err()
        );
        let store = open();
        assert!(store.restored_authorities(origin).unwrap().is_empty());
        let first = row(3);
        let mailbox = first.mailbox;
        let wire = first.wire.clone();
        store
            .restore_public_account(
                account,
                origin,
                42,
                Authority::default(),
                RetainedRows {
                    mail: vec![first],
                    routes: vec![(mailbox, 4_000_000_000_000)],
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            open()
                .restored_authorities("https://other.example")
                .is_err()
        );
        assert!(
            open()
                .restore_public_account(
                    account,
                    origin,
                    0,
                    Authority::default(),
                    Default::default()
                )
                .is_err()
        );
        open()
            .restore_public_account([2; 32], origin, 0, Authority::default(), Default::default())
            .unwrap();
        assert!(
            open()
                .restore_public_account(
                    [2; 32],
                    origin,
                    0,
                    Authority::default(),
                    Default::default()
                )
                .is_err()
        );
        let mut store = open();
        assert_eq!(store.restored_authorities(origin).unwrap().len(), 2);
        let public = store.enable_public_custody().unwrap();
        assert_eq!(public.inventory(&account).unwrap(), vec![mailbox]);
        assert!(public.inventory(&[2; 32]).unwrap().is_empty());
        assert_eq!(
            public
                .read_page(&account, &mailbox, 0, Access::Scoped, &[7; 32])
                .unwrap()
                .items
                .len(),
            1
        );
        assert_eq!(
            public
                .deposit(&account, &mailbox, &wire, Access::Scoped)
                .unwrap(),
            (7, 4_000_000_000_000, None)
        );
        let next = row(4);
        assert_eq!(
            public
                .deposit(&account, &next.mailbox, &next.wire, Access::Scoped)
                .unwrap()
                .0,
            43
        );
    }
}
