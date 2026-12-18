use super::*;

// Older builds can still write after a downgrade. Null out derived fields
// when a legacy writer changes the signed summary and repair them on reopen.
pub(super) fn initialize(db: &Connection) -> Result<()> {
    if !db.table_exists(None, "nearby_forum_hosting")? {
        db.execute_batch("CREATE TABLE nearby_forum_hosting(account BLOB NOT NULL,device BLOB NOT NULL,PRIMARY KEY(account,device));
          INSERT INTO nearby_forum_hosting SELECT account,device FROM nearby_forum_sharing WHERE enabled=1;")?;
    }
    for (table, prefix, condition) in [
        (
            "nearby_forum_original",
            "account,device",
            "body IS NOT NULL",
        ),
        ("nearby_forum_reader", "account", "withdrawn=0"),
    ] {
        if !db.column_exists(None, table, "forum_updated")? {
            db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN forum_updated INTEGER;
                ALTER TABLE {table} ADD COLUMN publisher TEXT; ALTER TABLE {table} ADD COLUMN indexed_revision INTEGER; ALTER TABLE {table} ADD COLUMN local_signer INTEGER;"))?;
        }
        db.execute_batch(&format!("CREATE INDEX IF NOT EXISTS {table}_updated ON {table}({prefix},forum_updated DESC,ordinal DESC) WHERE {condition};
           CREATE INDEX IF NOT EXISTS {table}_publisher ON {table}({prefix},publisher,forum_updated DESC,ordinal DESC) WHERE {condition};
           CREATE TRIGGER IF NOT EXISTS {table}_invalidate AFTER UPDATE OF summary ON {table}
           WHEN NEW.indexed_revision IS NOT NEW.revision
           BEGIN UPDATE {table} SET forum_updated=NULL,publisher=NULL WHERE ordinal=NEW.ordinal; END;"))?;
        let mut select=db.prepare(&format!("SELECT ordinal,summary FROM {table} WHERE ordinal>?1 AND forum_updated IS NULL ORDER BY ordinal LIMIT 128"))?;
        let mut update=db.prepare(&format!("UPDATE {table} SET forum_updated=?1,publisher=?2,indexed_revision=revision,local_signer=(device=?4) WHERE ordinal=?3"))?;
        let mut cursor = i64::MIN;
        loop {
            let batch = select
                .query_map([cursor], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if batch.is_empty() {
                break;
            }
            for (ordinal, raw) in batch {
                cursor = ordinal;
                let s = decode(&raw)?;
                update.execute(params![
                    i64::try_from(s.updated_at_ms).unwrap_or(i64::MAX),
                    s.certificate.account_id(),
                    ordinal,
                    s.certificate.device_ed25519_pub
                ])?;
            }
        }
    }
    Ok(())
}

pub(crate) type LocalWorkspace = (Option<String>, Vec<(String, String, u64)>);
impl ForumStore {
    pub(crate) fn hosting(&self) -> Result<bool> {
        self.read(|db| self.hosting_on(db))
    }
    pub(super) fn hosting_on(&self, db: &Connection) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM nearby_forum_hosting WHERE account=?1 AND device=?2)",
            params![self.account, self.device],
            |r| r.get(0),
        )?)
    }
    pub(crate) fn set_hosting(&self, enabled: bool) -> Result<()> {
        self.write(|db| {
            let sql = if enabled {
                "INSERT OR IGNORE INTO nearby_forum_hosting VALUES(?1,?2)"
            } else {
                "DELETE FROM nearby_forum_hosting WHERE account=?1 AND device=?2"
            };
            db.execute(sql, params![self.account, self.device])?;
            Ok(())
        })
    }
    pub(crate) fn workspace(&self) -> Result<LocalWorkspace> {
        self.read(|db|{
            let draft=db.query_row("SELECT draft FROM nearby_forum_draft WHERE account=?1 AND device=?2",params![self.account,self.device],|r|r.get(0)).optional()?;
            let mut q=db.prepare("SELECT author,lower(hex(id)),revision FROM nearby_forum_seen WHERE account=?1 AND device=?2 ORDER BY seq LIMIT 2048")?;
            let seen=q.query_map(params![self.account,self.device],|r|Ok((r.get(0)?,r.get(1)?,r.get::<_,i64>(2)? as u64)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((draft,seen))
        })
    }

    pub(crate) fn replace_draft(&self, previous: Option<&str>, draft: Option<&str>) -> Result<()> {
        if draft.is_some_and(|d| {
            d.len() > 640 * 1024
                || !serde_json::from_str::<serde_json::Value>(d).is_ok_and(|v| v.is_object())
        }) {
            return Err(reject("Invalid forum draft"));
        }
        self.write(|db| {
            let current: Option<String> = db
                .query_row(
                    "SELECT draft FROM nearby_forum_draft WHERE account=?1 AND device=?2",
                    params![self.account, self.device],
                    |r| r.get(0),
                )
                .optional()?;
            if current.as_deref() == draft {
                return Ok(());
            }
            if current.as_deref() != previous {
                return Err(reject("Forum draft changed. Reopen the forum."));
            }
            if let Some(value) = draft {
                db.execute(
                    "INSERT OR REPLACE INTO nearby_forum_draft VALUES(?1,?2,?3)",
                    params![self.account, self.device, value],
                )?;
            } else {
                db.execute(
                    "DELETE FROM nearby_forum_draft WHERE account=?1 AND device=?2",
                    params![self.account, self.device],
                )?;
            }
            Ok(())
        })
    }

    pub(crate) fn mark_read(&self, author: &str, id: [u8; 16], revision: u64) -> Result<()> {
        if author.is_empty() || author.len() > 128 || revision == 0 || revision > i64::MAX as u64 {
            return Err(reject("Invalid reading record"));
        }
        self.write(|db|{
            db.execute("INSERT OR REPLACE INTO nearby_forum_seen(account,device,author,id,revision) VALUES(?1,?2,?3,?4,?5)",params![self.account,self.device,author,id,revision as i64])?;
            db.execute("DELETE FROM nearby_forum_seen WHERE account=?1 AND device=?2 AND seq <= (SELECT seq FROM nearby_forum_seen WHERE account=?1 AND device=?2 ORDER BY seq DESC LIMIT 1 OFFSET 2048)",params![self.account,self.device])?;
            Ok(())
        })
    }
}
