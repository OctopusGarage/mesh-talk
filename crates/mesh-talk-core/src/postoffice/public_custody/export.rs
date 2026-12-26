//! Offline account export. The caller owns the profile lease through signing.
use super::{
    PublicCustody,
    directory::DirectoryEntry,
    restore::{RetainedAlert, RetainedMail, RetainedRows},
};
use crate::{eventlog::LogError, postoffice::IndexedPostOffice};
use mesh_talk_protocol::mailbox::browser::public_custody_allows;
use rusqlite::OptionalExtension;

impl IndexedPostOffice {
    pub fn existing_public_custody(&self) -> Option<&PublicCustody> {
        self.public_custody.as_ref()
    }

    pub fn export_public_rows(
        &self,
        account: &[u8; 32],
        origin: &str,
    ) -> Result<(u64, RetainedRows), LogError> {
        let invalid = || LogError::AdmissionRejected("invalid public office export".into());
        let origins = origin
            .parse::<crate::browser_gateway::PwaOrigins>()
            .map_err(|_| invalid())?;
        let trusted = |owner: &str| origins.iter_origins().any(|item| item == owner);
        let public = self.public_custody.as_ref().ok_or_else(invalid)?;
        if std::sync::Arc::strong_count(&self.state) != 1 || public.changes.sender_count() != 1 {
            return Err(invalid());
        }
        public.profile.database().read(|db| {
            let cursor = db.query_row(
                "SELECT high_water FROM public_custody_cursor WHERE account=?1",
                [account],
                |r| r.get::<_,i64>(0)
            ).optional()?.unwrap_or(0) as u64;
            let mut rows = RetainedRows::default();
            let mut alerts = db.prepare(
                "SELECT device,mailbox,provider,subscription,token,due,attempts,revision,origin
                 FROM public_alerts WHERE account=?1 ORDER BY device,mailbox")?;
            let mut alerts = alerts.query([account])?;
            while let Some(row) = alerts.next()? {
                let owner = row.get::<_, String>(8)?;
                if !trusted(&owner) { return Err(invalid()); }
                let due = row.get::<_, Option<i64>>(5)?;
                let attempts = match (due, row.get::<_, u32>(6)?) {
                    (Some(_), super::alerts::UNSENT_TEST) => -1,
                    (_, count) => count as i32,
                };
                rows.alerts.push(RetainedAlert {
                    origin:owner,
                    device:row.get(0)?, mailbox:row.get(1)?, provider:row.get(2)?,
                    subscription:row.get(3)?, token:row.get(4)?, due,
                    attempts, revision:row.get(7)?,
                });
            }
            let mut size = 0;
            let mut mail = db.prepare(
                "SELECT cursor,mailbox,wire,expires FROM public_custody_mail
                 WHERE account=?1 ORDER BY cursor")?;
            for row in mail.query_map([account], |r| Ok(RetainedMail {
                cursor: r.get::<_,i64>(0)? as u64,
                mailbox: r.get(1)?,
                wire: r.get(2)?,
                expires: r.get::<_,i64>(3)? as u64,
            }))? {
                let row = row?;
                if !public_custody_allows(rows.mail.len() as u32, size, row.wire.len() as u32) {
                    return Err(invalid());
                }
                size += row.wire.len() as u32;
                rows.mail.push(row);
            }
            let mut routes = db.prepare(
                "SELECT mailbox,expires FROM public_routes WHERE account=?1 ORDER BY mailbox"
            )?;
            rows.routes = routes.query_map([account], |r| {
                Ok((r.get(0)?, r.get::<_,i64>(1)? as u64))
            })?.collect::<Result<_,_>>()?;
            let mut directory = db.prepare(
                "SELECT device,mailbox,revision,data FROM public_directory
                 WHERE account=?1 ORDER BY device,mailbox"
            )?;
            rows.directory = directory.query_map([account], |r| Ok(DirectoryEntry {
                device: r.get(0)?,
                mailbox: r.get(1)?,
                revision: r.get::<_,i64>(2)? as u64,
                data: r.get(3)?,
            }))?.collect::<Result<_,_>>()?;
            let mut keys = db.prepare(
                "SELECT device,origin,credential FROM public_passkeys WHERE account=?1 ORDER BY device"
            )?;
            let mut keys = keys.query([account])?;
            while let Some(row) = keys.next()? {
                let owner = row.get::<_, String>(1)?;
                if !trusted(&owner) { return Err(invalid()); }
                let key = serde_json::from_str(&row.get::<_,String>(2)?).map_err(|_|invalid())?;
                rows.passkeys.push((row.get(0)?,owner,key));
            }
            Ok((cursor,rows))
        })
    }
}
