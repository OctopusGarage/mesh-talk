//! A retained copy is hosted by a consenting member. It has its own
//! ciphertext, identity, and lifetime. No personal grant is inherited.
use super::*;

impl Node {
    fn require_drive_group(&self, group: &str) -> Result<(), NodeError> {
        let channel = super::super::favorites::conversation(group)
            .filter(|id| hex::encode(id.as_bytes()) == group)
            .ok_or_else(|| invalid("Invalid group"))?;
        if self.channel_owner_account_id(channel).is_none() || !self.channel_can_send(channel)? {
            return Err(invalid("Current account group required"));
        }
        Ok(())
    }

    pub(super) fn archive_import(
        &self,
        group: &str,
        path: &Path,
        guard: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<DrivePage, NodeError> {
        self.require_drive_group(group)?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| invalid("Missing file name"))?;
        name_ok(name)?;
        self.drive_cleanup()?;
        let owner = self.account_id();
        let id = Uuid::new_v4().to_string();
        let root = self.drive_root();
        guard(&mut || self.reserve_drive_file(&id))?;
        let result = (|| {
            let data = objects::prepare(&root, &id, path, &mut || guard(&mut || Ok(())))?;
            let mut published = false;
            guard(&mut || {
                self.require_drive_group(group)?;
                self.storage.database().transaction(|c|{
                    self.storage.check_participant_account_on(c)?;
                    let count_sql="SELECT count(*) FROM drive_archive_v1 WHERE owner=?";
                    let count:i64=c.query_row(count_sql,[&owner],|r|r.get(0))?;
                    if count>=4096 {return Err(reject("Group archive limit reached"));}
                    let sql="INSERT INTO drive_archive_v1(owner,id,space,name,size,secret,digest,modified)
                        VALUES(?,?,?,?,?,?,?,?)";
                    let now=super::super::node::now_millis() as i64;
                    let args=params![owner,id,group,name,data.size as i64,data.key.as_bytes(),data.digest,now];
                    c.execute(sql,args)?;
                    catalog::finish_reservation(c,&owner,&id)?;
                    Ok(())
                })?;
                published = true;
                Ok(())
            })?;
            if !published {
                return Err(NodeError::RequestConflict);
            }
            Ok(DrivePage::default())
        })();
        if result.is_err() {
            self.drive_remove_pending(&id)?;
        }
        result
    }

    pub(super) fn archive_list(&self, group: &str, offset: u32) -> Result<DrivePage, NodeError> {
        self.drive_cleanup()?;
        // Hosts must be able to erase their own stored bytes after leaving.
        // An empty selector is a local inventory, never a network request.
        self.drive_read(|c,owner|{
            let mut stmt=c.prepare("SELECT id,name,size,modified,space,digest FROM drive_archive_v1
                WHERE owner=?1 AND (?2='' OR space=?2) ORDER BY modified DESC,id LIMIT 101 OFFSET ?3")?;
            let rows=stmt.query_map(params![owner,group,offset],|r|Ok(DriveEntry{
                sha256: Some(hex::encode(r.get::<_, [u8; 32]>(5)?)), access_mask: 0,
                id:r.get(0)?,name:r.get(1)?,size:nonnegative(r,2)?,modified:r.get(3)?,
                parent:r.get(4)?,folder:false,revision:1,shared:true,replicas:0,
            }))?;
            let mut entries=rows.collect::<Result<Vec<_>,_>>()?;
            let more = crate::node::catalog::take_page(&mut entries, 100);
            let bytes=c.query_row("SELECT coalesce(sum(size),0) FROM drive_archive_v1
                WHERE owner=?1 AND (?2='' OR space=?2)",params![owner,group],|r|nonnegative(r,0))?;
            Ok(DrivePage{entries,more,bytes,..Default::default()})
        })
    }

    pub(super) fn archive_remove(&self, group: &str, id: &str) -> Result<(), NodeError> {
        self.drive_read(|_, _| Ok(()))?;
        self.storage.database().transaction(|c| {
            self.storage.check_participant_account_on(c)?;
            let owner = self.account_id();
            let sql = "DELETE FROM drive_archive_v1 WHERE owner=? AND id=? AND space=?";
            if c.execute(sql, params![owner, id, group])? != 1 {
                return Err(LogError::StaleCursor);
            }
            c.execute(
                "INSERT INTO drive_pending_v1 VALUES(?,?,'')",
                params![owner, id],
            )?;
            Ok(())
        })?;
        Ok(())
    }
    pub(super) fn archive_object(&self, id: &str, group: &str) -> Result<Object, NodeError> {
        let uuid = Uuid::parse_str(id).map_err(|_| invalid("Invalid archive identifier"))?;
        self.drive_read(|c,owner|{
            let sql="SELECT size,secret,digest FROM drive_archive_v1 WHERE owner=? AND id=? AND space=?";
            Ok(c.query_row(sql,params![owner,id,group],|r|Ok(Object{
                id:uuid,size:nonnegative(r,0)?,key:r.get(1)?,digest:r.get(2)?,
            }))?)
        })
    }
}
