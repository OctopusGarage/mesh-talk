//! Confirmed device-local export locations. Native callers upsert a single
//! receipt, so simultaneous manual exports cannot replace each other's paths.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS download_receipts(
    owner TEXT NOT NULL, account TEXT NOT NULL, device TEXT NOT NULL,
    file TEXT NOT NULL, path TEXT NOT NULL, legacy INTEGER NOT NULL,
    UNIQUE(owner,account,device,file));
CREATE TABLE IF NOT EXISTS download_saved_times(
    owner TEXT NOT NULL, account TEXT NOT NULL, device TEXT NOT NULL,
    file TEXT NOT NULL, saved INTEGER NOT NULL, PRIMARY KEY(owner,account,device,file)) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS retire_download_time AFTER DELETE ON download_receipts
BEGIN DELETE FROM download_saved_times WHERE owner=OLD.owner AND account=OLD.account AND device=OLD.device AND file=OLD.file; END;
CREATE INDEX IF NOT EXISTS download_receipt_scope ON download_receipts(owner,account,device,legacy);
CREATE TABLE IF NOT EXISTS download_receipt_tickets(
    token TEXT PRIMARY KEY, owner TEXT NOT NULL, account TEXT NOT NULL, device TEXT NOT NULL,
    file TEXT NOT NULL, superseded INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS download_ticket_scope ON download_receipt_tickets(owner,account,device,file);
CREATE TABLE IF NOT EXISTS download_receipt_imports(
    owner TEXT NOT NULL, account TEXT NOT NULL, device TEXT NOT NULL,
    PRIMARY KEY(owner,account,device)) WITHOUT ROWID;";

fn reclaim(
    c: &rusqlite::Connection,
    owner: &str,
    account: &str,
    device: &str,
) -> Result<(), LogError> {
    c.execute(
        "DELETE FROM download_receipts WHERE rowid IN
        (SELECT rowid FROM download_receipts WHERE owner=?1 AND account=?2 AND device=?3
         ORDER BY legacy, rowid DESC LIMIT -1 OFFSET 500)",
        params![owner, account, device],
    )?;
    Ok(())
}
pub(super) struct ReceiptKey<'a> {
    pub owner: &'a str,
    pub account: String,
    pub device: String,
    pub file: String,
}

impl<'a> ReceiptKey<'a> {
    pub fn new(node: &Node, owner: &'a str, file: ConversationId) -> Self {
        Self {
            owner,
            account: node.account_id(),
            device: node.user_id(),
            file: hex::encode(file.as_bytes()),
        }
    }

    pub fn reserve(&self, db: &Connection, ticket: &str) -> Result<(), LogError> {
        db.execute_batch(SCHEMA)?;
        db.execute(
            "INSERT INTO download_receipt_tickets(token,owner,account,device,file) VALUES(?1,?2,?3,?4,?5)",
            params![ticket, self.owner, self.account, self.device, self.file],
        )?;
        Ok(())
    }

    /// A pre-ticket journal predates all current receipts and outstanding actions.
    pub fn import_automatic(&self, db: &Connection, path: &str) -> Result<(), LogError> {
        db.execute_batch(SCHEMA)?;
        db.execute(
            "INSERT OR IGNORE INTO download_receipts(owner,account,device,file,path,legacy)
             SELECT ?1,?2,?3,?4,?5,0 WHERE NOT EXISTS
             (SELECT 1 FROM download_receipt_tickets WHERE owner=?1 AND account=?2 AND device=?3 AND file=?4)",
            params![self.owner, self.account, self.device, self.file, path],
        )?;
        reclaim(db, self.owner, &self.account, &self.device)
    }

    pub fn commit(
        &self,
        db: &Connection,
        path: &str,
        ticket: Option<&str>,
    ) -> Result<(), LogError> {
        db.execute_batch(SCHEMA)?;
        let order = if let Some(token) = ticket {
            let reserved = db
                .query_row(
                    "SELECT rowid,superseded FROM download_receipt_tickets
                 WHERE token=?1 AND owner=?2 AND account=?3 AND device=?4 AND file=?5",
                    params![token, self.owner, self.account, self.device, self.file],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
                )
                .optional()?;
            let Some((order, stale)) = reserved else {
                return Ok(());
            };
            db.execute(
                "DELETE FROM download_receipt_tickets WHERE token=?1",
                [token],
            )?;
            if stale {
                return Ok(());
            }
            order
        } else {
            i64::MAX
        };
        if super::export::has_export_table(db)? {
            // Retire pre-ticket automatic receipt claims while the newer save is
            // known, including when its path will eventually leave the 500-row cache.
            db.execute(
                "UPDATE automatic_file_exports SET intent=json_set(intent,'$.ordered_receipt',json('true'))
                 WHERE owner=?1 AND account=?2 AND device=?3 AND file=?4
                 AND coalesce(json_extract(intent,'$.ordered_receipt'),0)=0",
                params![self.owner, self.account, self.device, self.file],
            )?;
        }
        db.execute(
            "UPDATE download_receipt_tickets SET superseded=1
             WHERE owner=?1 AND account=?2 AND device=?3 AND file=?4 AND rowid<?5",
            params![self.owner, self.account, self.device, self.file, order],
        )?;
        let inserted = db.execute(
            "INSERT OR REPLACE INTO download_receipts(owner,account,device,file,path,legacy)
             SELECT ?1,?2,?3,?4,?5,0 WHERE NOT EXISTS
             (SELECT 1 FROM download_receipts WHERE owner=?1 AND account=?2 AND device=?3
              AND file=?4 AND path=?5 AND legacy=0)",
            params![self.owner, self.account, self.device, self.file, path],
        )?;
        if inserted > 0 {
            db.execute(
                "INSERT OR REPLACE INTO download_saved_times VALUES(?1,?2,?3,?4,?5)",
                params![
                    self.owner,
                    self.account,
                    self.device,
                    self.file,
                    crate::node::node::now_millis() as i64
                ],
            )?;
        }
        reclaim(db, self.owner, &self.account, &self.device)
    }
}
impl Node {
    pub fn download_saved_time(&self, owner: &str, file: &str) -> Result<Option<i64>, NodeError> {
        let account = self.account_id();
        let device = self.user_id();
        Ok(self.storage.database().read(|db| {
            let available = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type='table' AND name='download_saved_times')",
                [],
                |row| row.get::<_, bool>(0),
            )?;
            if !available {
                return Ok(None);
            }
            Ok(db
                .query_row(
                    "SELECT saved FROM download_saved_times
                     WHERE owner=?1 AND account=?2 AND device=?3 AND file=?4",
                    params![owner, account, device, file],
                    |row| row.get(0),
                )
                .optional()?)
        })?)
    }

    pub fn record_download_receipt(
        &self,
        owner: &str,
        file: ConversationId,
        path: &Path,
    ) -> Result<(), NodeError> {
        if path.as_os_str().is_empty() {
            return Err(NodeError::InvalidInput("empty export destination".into()));
        }
        let path = std::path::absolute(path).map_err(|e| NodeError::File(e.to_string()))?;
        let destination = path
            .to_str()
            .filter(|s| !s.is_empty() && s.len() <= 32768)
            .ok_or_else(|| NodeError::File("invalid receipt path".into()))?;
        let key = ReceiptKey::new(self, owner, file);
        self.storage.database().transaction(|db| {
            self.storage.check_participant_account_on(db)?;
            key.commit(db, destination, None)
        })?;
        Ok(())
    }

    /// Called only after a confirmed missing destination and explicit user action.
    /// Preserve consent and completion history. Queue demand before retiring the
    /// receipt so an interrupted retry cannot strand an accepted attachment.
    pub fn recover_missing_export(
        &self,
        owner: &str,
        file: ConversationId,
        expected: &str,
    ) -> Result<bool, NodeError> {
        let key = ReceiptKey::new(self, owner, file);
        if !self.file_ready_to_save(file)?
            && self.attachment_consent_status(file)? == Some(crate::node::ReceiveDecision::Accepted)
        {
            self.files
                .lock()
                .expect("files lock")
                .request_download(file)?;
            self.note_file_download_demand(file);
        }
        Ok(self.storage.database().transaction(|db| {
            self.storage.check_participant_account_on(db)?;
            Ok(db.execute(
                "DELETE FROM download_receipts WHERE owner=?1 AND account=?2 AND device=?3 AND file=?4 AND path=?5",
                params![owner, key.account, key.device, key.file, expected],
            )? == 1)
        })?)
    }

    /// Import the owner-scoped WebView map once, preserving any fresher native
    /// receipts written before the renderer's first restore. Empty native state
    /// after eviction cannot resurrect a historical browser path.
    pub fn download_receipts(
        &self,
        owner: &str,
        legacy: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, NodeError> {
        if legacy.len() > 500
            || legacy.iter().any(|(id, path)| {
                id.is_empty() || id.len() > 128 || path.is_empty() || path.len() > 32768
            })
        {
            return Err(NodeError::InvalidInput(
                "invalid legacy download receipts".into(),
            ));
        }
        let account = self.account_id();
        let device = self.user_id();
        let db = self.storage.database();
        let imported = db.read(|c| {
            let has_table = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='download_receipt_imports')",
                [],
                |r| r.get::<_, bool>(0),
            )?;
            if !has_table {
                return Ok(false);
            }
            let marker = c.query_row(
                "SELECT 1 FROM download_receipt_imports WHERE owner=?1 AND account=?2 AND device=?3",
                params![owner, account, device],
                |_| Ok(()),
            ).optional()?;
            Ok(marker.is_some())
        })?;
        if !imported {
            db.transaction(|c| {
                self.storage.check_participant_account_on(c)?;
                c.execute_batch(SCHEMA)?;
                let inserted = c.execute(
                    "INSERT OR IGNORE INTO download_receipt_imports VALUES(?1,?2,?3)",
                    params![owner, account, device],
                )?;
                if inserted != 0 {
                    let mut insert = c.prepare_cached(
                        "INSERT OR IGNORE INTO download_receipts(owner,account,device,file,path,legacy)
                         VALUES(?1,?2,?3,?4,?5,1)",
                    )?;
                    for (file, path) in legacy {
                        insert.execute(params![owner, account, device, file, path])?;
                    }
                    reclaim(c, owner, &account, &device)?;
                }
                Ok(())
            })?;
        }
        Ok(db.read(|c| {
            let mut statement = c.prepare_cached(
                "SELECT file,path FROM download_receipts WHERE owner=?1 AND account=?2 AND device=?3",
            )?;
            let rows = statement.query_map(params![owner, account, device], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?)
    }
}
