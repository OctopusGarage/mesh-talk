//! Confirmed device-local export locations. Native callers upsert a single
//! receipt, so simultaneous manual exports cannot replace each other's paths.
use super::*;
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS download_receipts(
    owner TEXT NOT NULL, account TEXT NOT NULL, device TEXT NOT NULL,
    file TEXT NOT NULL, path TEXT NOT NULL, legacy INTEGER NOT NULL,
    UNIQUE(owner,account,device,file));
CREATE INDEX IF NOT EXISTS download_receipt_scope ON download_receipts(owner,account,device,legacy);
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
impl Node {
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
        let account = self.account_id();
        let device = self.user_id();
        let id = hex::encode(file.as_bytes());
        self.storage.database().transaction(|c| {
            self.storage.check_participant_account_on(c)?;
            c.execute_batch(SCHEMA)?;
            c.execute(
                "INSERT OR REPLACE INTO download_receipts(owner,account,device,file,path,legacy)
                 SELECT ?1,?2,?3,?4,?5,0 WHERE NOT EXISTS
                 (SELECT 1 FROM download_receipts WHERE owner=?1 AND account=?2 AND device=?3
                  AND file=?4 AND path=?5 AND legacy=0)",
                params![owner, account, device, id, destination],
            )?;
            reclaim(c, owner, &account, &device)
        })?;
        Ok(())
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
