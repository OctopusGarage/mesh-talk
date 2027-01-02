//! Portable snapshots include live personal files only. The recovery key
//! authenticates the manifest; its per-object keys never appear in the clear
//! on disk. Restores create new identities and carry no access grants.
use super::*;
use crate::recovery::key::RecoveryKey;
use mesh_storage::{EncryptionKey, decrypt_data, encrypt_data};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use zeroize::Zeroizing;
const MAGIC: &[u8; 8] = b"MTDRV001";
const MAX_HEADER: usize = 16 << 20;
const MAX_ITEMS: usize = 16384;
#[derive(Serialize, Deserialize)]
struct Record {
    id: String,
    parent: String,
    name: String,
    size: u64,
    key: Option<[u8; 32]>,
    digest: Option<[u8; 32]>,
}
fn broken() -> NodeError {
    invalid("Invalid drive backup or recovery key")
}
fn encryption(key: &str) -> Result<EncryptionKey, NodeError> {
    let parsed = RecoveryKey::parse(key).map_err(|_| broken())?;
    Ok(EncryptionKey::from_derived_key(*parsed.as_bytes()))
}

impl Record {
    fn object(&self) -> Result<Object, NodeError> {
        Ok(Object {
            id: Uuid::parse_str(&self.id).map_err(|_| broken())?,
            size: self.size,
            key: self.key.ok_or_else(broken)?,
            digest: self.digest.ok_or_else(broken)?,
        })
    }
}

fn bytes(records: &[Record]) -> Result<u64, NodeError> {
    if records.len() > MAX_ITEMS {
        return Err(broken());
    }
    let mut sum = 0;
    for r in records {
        if r.size > 64 << 30
            || r.key.is_some() != r.digest.is_some()
            || (r.key.is_none() && r.size != 0)
        {
            return Err(broken());
        }
        sum += r.size + r.size.div_ceil(256 * 1024) * 28;
    }
    Ok(sum)
}
fn copy_verified(
    record: &Record,
    source: &mut impl Read,
    dest: &mut impl Write,
    check: &mut impl FnMut() -> Result<(), NodeError>,
) -> Result<(), NodeError> {
    let object = record.object()?;
    let mut verify = replica::Verifier::new(&object);
    let mut left = object.size + object.size.div_ceil(256 * 1024) * 28;
    let mut buf = vec![0u8; 32768];
    while left > 0 {
        check()?;
        let n = left.min(buf.len() as u64) as usize;
        source.read_exact(&mut buf[..n]).map_err(io)?;
        verify.push(&buf[..n])?;
        dest.write_all(&buf[..n]).map_err(io)?;
        left -= n as u64;
    }
    verify.finish(&object)
}

impl Node {
    fn drive_manifest(&self) -> Result<Vec<Record>, NodeError> {
        self.drive_read(|c, owner| {
            let sql = "WITH RECURSIVE tree(id,depth) AS (
                SELECT id,0 FROM drive_v1 WHERE owner=?1 AND parent='' AND trash=0
                UNION ALL SELECT d.id,t.depth+1 FROM drive_v1 d JOIN tree t ON d.parent=t.id
                WHERE d.owner=?1 AND d.trash=0 AND t.depth<63)
                SELECT d.id,d.parent,d.name,d.size,d.secret,d.digest FROM drive_v1 d
                JOIN tree t ON d.id=t.id WHERE d.owner=?1 ORDER BY t.depth,d.id LIMIT 16385";
            let mut stmt = c.prepare(sql)?;
            let rows = stmt.query_map([owner], |r| {
                Ok(Record {
                    id: r.get(0)?,
                    parent: r.get(1)?,
                    name: r.get(2)?,
                    size: nonnegative(r, 3)?,
                    key: r.get(4)?,
                    digest: r.get(5)?,
                })
            })?;
            let records = rows.collect::<Result<Vec<_>, _>>()?;
            let count: i64 = c.query_row(
                "SELECT count(*) FROM drive_v1 WHERE owner=? AND trash=0",
                [owner],
                |r| r.get(0),
            )?;
            if records.len() as i64 != count {
                return Err(reject("Incomplete drive hierarchy"));
            }
            Ok(records)
        })
    }
    pub(super) fn drive_backup(
        &self,
        path: &Path,
        key: &str,
        guard: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<DrivePage, NodeError> {
        let key = encryption(key)?;
        let records = self.drive_manifest()?;
        let body = bytes(&records)?;
        let header = Zeroizing::new(serde_json::to_vec(&records).map_err(|_| broken())?);
        if header.len() + 16 > MAX_HEADER {
            return Err(broken());
        }
        let (sealed, nonce) = encrypt_data(&header, &key).map_err(|_| broken())?;
        let parent = path.parent().ok_or_else(broken)?;
        if crate::storage::space::available_bytes(parent).map_err(io)?
            < body + sealed.len() as u64 + (64 << 20) + 24
        {
            return Err(invalid("Not enough space for a drive backup"));
        }
        let mut out = tempfile::NamedTempFile::new_in(parent).map_err(io)?;
        out.write_all(MAGIC).map_err(io)?;
        out.write_all(&(sealed.len() as u32).to_le_bytes())
            .map_err(io)?;
        out.write_all(&nonce).map_err(io)?;
        out.write_all(&sealed).map_err(io)?;
        let root = self.drive_root();
        for record in records.iter().filter(|r| r.key.is_some()) {
            let mut object = File::open(root.join(record.object()?.id.to_string())).map_err(io)?;
            copy_verified(record, &mut object, &mut out, &mut || guard(&mut || Ok(())))?;
            if object.read(&mut [0u8; 1]).map_err(io)? != 0 {
                return Err(broken());
            }
        }
        out.as_file().sync_all().map_err(io)?;
        let mut out = Some(out);
        guard(&mut || {
            out.take()
                .ok_or_else(broken)?
                .persist_noclobber(path)
                .map_err(|e| io(e.error))?;
            super::super::media_store::sync_parent(path).map_err(io)
        })?;
        Ok(DrivePage::default())
    }

    pub(super) fn drive_recover(
        &self,
        path: &Path,
        key: &str,
        guard: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<DrivePage, NodeError> {
        let key = encryption(key)?;
        if !path.symlink_metadata().map_err(io)?.is_file() {
            return Err(broken());
        }
        let mut input = File::open(path).map_err(io)?;
        let mut prefix = [0u8; 24];
        input.read_exact(&mut prefix).map_err(io)?;
        let len = u32::from_le_bytes(prefix[8..12].try_into().map_err(|_| broken())?) as usize;
        if &prefix[..8] != MAGIC || !(16..=MAX_HEADER).contains(&len) {
            return Err(broken());
        }
        let mut sealed = vec![0u8; len];
        input.read_exact(&mut sealed).map_err(io)?;
        let nonce = prefix[12..].try_into().map_err(|_| broken())?;
        let clear = Zeroizing::new(decrypt_data(&sealed, &nonce, &key).map_err(|_| broken())?);
        let records: Vec<Record> = serde_json::from_slice(&clear).map_err(|_| broken())?;
        let total = bytes(&records)?;
        if input.metadata().map_err(io)?.len() != total + len as u64 + 24 {
            return Err(broken());
        }
        self.drive_cleanup()?;
        let root = self.drive_root();
        std::fs::create_dir_all(&root).map_err(io)?;
        if crate::storage::space::available_bytes(&root).map_err(io)? < total + (64 << 20) {
            return Err(invalid("Not enough space to recover drive"));
        }
        let owner = self.account_id();
        let mut mapping = HashMap::new();
        mapping.insert(String::new(), (String::new(), 0));
        let mut rows = Vec::new();
        for record in &records {
            name_ok(&record.name)?;
            Uuid::parse_str(&record.id).map_err(|_| broken())?;
            let (parent, depth) = mapping.get(&record.parent).cloned().ok_or_else(broken)?;
            if depth >= 64 {
                return Err(broken());
            }
            let id = Uuid::new_v4().to_string();
            let nesting = if record.key.is_some() { 64 } else { depth + 1 };
            if mapping
                .insert(record.id.clone(), (id.clone(), nesting))
                .is_some()
            {
                return Err(broken());
            }
            rows.push((id, parent, record));
        }
        guard(&mut || {
            self.storage.database().transaction(|c| {
                self.storage.check_participant_account_on(c)?;
                for (id, _, record) in &rows {
                    if record.key.is_some() {
                        catalog::reserve(c, &owner, id)?;
                    }
                }
                Ok(())
            })?;
            Ok(())
        })?;
        let result = (|| {
            for (id, _, record) in &rows {
                if record.key.is_none() {
                    continue;
                }
                let mut file = File::create_new(root.join(id)).map_err(io)?;
                copy_verified(record, &mut input, &mut file, &mut || guard(&mut || Ok(())))?;
                file.sync_all().map_err(io)?;
            }
            super::super::media_store::sync_parent(&root.join("entry")).map_err(io)?;
            let mut published = false;
            guard(&mut || {
                self.storage.database().transaction(|c|{
                    self.storage.check_participant_account_on(c)?;
                    let count:i64=c.query_row("SELECT count(*) FROM drive_v1 WHERE owner=?",[&owner],|r|r.get(0))?;
                    if count as usize+rows.len()>MAX_ITEMS{return Err(reject("Drive entry limit reached"));}
                    let sql="INSERT INTO drive_v1(owner,id,parent,name,size,secret,digest,modified) VALUES(?,?,?,?,?,?,?,?)";
                    let mut insert=c.prepare(sql)?;
                    let now=super::super::node::now_millis() as i64;
                    for (id,parent,r) in &rows{
                        insert.execute(params![owner,id,parent,r.name,r.size as i64,r.key,r.digest,now])?;
                        if r.key.is_some(){catalog::finish_reservation(c,&owner,id)?;}
                    }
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
            for (id, _, record) in &rows {
                if record.key.is_some() {
                    self.drive_remove_pending(id)?;
                }
            }
        }
        result
    }
}

#[test]
fn portable_drive_limits_empty_folders_even_without_file_bytes() {
    let records: Vec<_> = (0..=MAX_ITEMS)
        .map(|_| Record {
            id: String::new(),
            parent: String::new(),
            name: String::new(),
            size: 0,
            key: None,
            digest: None,
        })
        .collect();
    assert_eq!(bytes(&records[..MAX_ITEMS]).unwrap(), 0);
    assert!(bytes(&records).is_err());
}
