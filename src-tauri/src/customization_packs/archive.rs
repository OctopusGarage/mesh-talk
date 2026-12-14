//! Lossless deduplication for original sticker ZIPs. Split only the encoded
//! image payloads. Preserve every header, descriptor, comment and signature.
//! This is an optional layout optimization, never an archive validator.
use super::*;
use mesh_talk_core::file::file_checksum;
use std::ops::Range;

pub(super) fn setup(db: &Connection) -> Result<(), CommandError> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS sticker_zip_bodies(hash BLOB PRIMARY KEY,body BLOB NOT NULL);
 CREATE TABLE IF NOT EXISTS sticker_zip_parts(pack TEXT,offset INTEGER,hash BLOB NOT NULL,PRIMARY KEY(pack,offset));
 CREATE INDEX IF NOT EXISTS sticker_zip_refs ON sticker_zip_parts(hash);").map_err(storage_error)
}
fn short(b: &[u8], n: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(n..n + 2)?.try_into().ok()?) as usize)
}
fn word(b: &[u8], n: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(n..n + 4)?.try_into().ok()?) as usize)
}
fn ranges(b: &[u8]) -> Option<Vec<Range<usize>>> {
    let end = b.len().checked_sub(22)?;
    let e = (end.saturating_sub(65535)..=end)
        .rev()
        .find(|&i| b[i..].starts_with(b"PK\x05\x06") && short(b, i + 20) == Some(end - i))?;
    let count = short(b, e + 10)?;
    if count > 256 || word(b, e + 4)? != 0 || short(b, e + 8)? != count {
        return None;
    }
    let mut pos = word(b, e + 16)?;
    let directory = pos;
    let mut parts = vec![];
    for _ in 0..count {
        let h = b.get(pos..)?;
        if !h.starts_with(b"PK\x01\x02") {
            return None;
        }
        let len = short(h, 28)?;
        let name = h.get(46..46 + len)?;
        let size = word(h, 20)?;
        if name.starts_with(b"images/") && size > 0 {
            let offset = word(h, 42)?;
            let local = b.get(offset..)?;
            if !local.starts_with(b"PK\x03\x04")
                || short(local, 26)? != len
                || local.get(30..30 + len)? != name
            {
                return None;
            }
            let start = offset + 30 + len + short(local, 28)?;
            if start > directory || size > directory - start {
                return None;
            }
            parts.push(start..start + size);
        }
        pos += 46 + len + short(h, 30)? + short(h, 32)?;
    }
    if pos != e {
        return None;
    }
    parts.sort_by_key(|r| r.start);
    if parts.windows(2).any(|r| r[0].end > r[1].start) {
        return None;
    }
    Some(parts)
}

pub(super) fn store(db: &Connection, id: &str, bytes: Option<&[u8]>) -> Result<bool, CommandError> {
    let mut split = false;
    let old = db
        .prepare("SELECT DISTINCT hash FROM sticker_zip_parts WHERE pack=?1")
        .map_err(storage_error)?
        .query_map([id], |r| r.get::<_, Vec<u8>>(0))
        .map_err(storage_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage_error)?;
    db.execute("DELETE FROM sticker_zip_parts WHERE pack=?1", [id])
        .map_err(storage_error)?;
    if let Some(b) = bytes
        && let Some(parts) = ranges(b)
        && !parts.is_empty()
    {
        split = true;
        let mut skeleton = Vec::new();
        let mut at = 0;
        for span in parts {
            skeleton.extend_from_slice(&b[at..span.start]);
            let body = &b[span.clone()];
            let hash = file_checksum(body);
            db.execute(
                "INSERT OR IGNORE INTO sticker_zip_bodies VALUES(?1,?2)",
                params![hash.as_slice(), body],
            )
            .map_err(storage_error)?;
            db.execute(
                "INSERT INTO sticker_zip_parts VALUES(?1,?2,?3)",
                params![id, span.start as i64, hash.as_slice()],
            )
            .map_err(storage_error)?;
            at = span.end;
        }
        skeleton.extend_from_slice(&b[at..]);
        let mut encoded = b"MTSZ1".to_vec();
        encoded.extend_from_slice(&file_checksum(b));
        encoded.extend_from_slice(&skeleton);
        db.execute(
            "UPDATE packs SET archive=?2 WHERE id=?1",
            params![id, encoded],
        )
        .map_err(storage_error)?;
    }
    for hash in old {
        db.execute("DELETE FROM sticker_zip_bodies WHERE hash=?1 AND NOT EXISTS(SELECT 1 FROM sticker_zip_parts WHERE hash=?1)",[hash]).map_err(storage_error)?;
    }
    Ok(split)
}
pub(super) fn restore(db: &Connection, id: &str, bytes: Vec<u8>) -> Result<Vec<u8>, CommandError> {
    if !bytes.starts_with(b"MTSZ1") {
        return Ok(bytes);
    }
    let bad = || storage_error("Incomplete sticker archive");
    let mut tail = bytes.get(37..).ok_or_else(bad)?;
    let mut out = Vec::new();
    let mut query=db.prepare("SELECT p.offset,b.body FROM sticker_zip_parts p JOIN sticker_zip_bodies b ON p.hash=b.hash WHERE p.pack=?1 ORDER BY p.offset LIMIT 257").map_err(storage_error)?;
    let mut rows = query.query([id]).map_err(storage_error)?;
    while let Some(row) = rows.next().map_err(storage_error)? {
        let offset =
            usize::try_from(row.get::<_, i64>(0).map_err(storage_error)?).map_err(|_| bad())?;
        let body = row
            .get_ref(1)
            .map_err(storage_error)?
            .as_blob()
            .map_err(storage_error)?;
        if offset > MAX_ARCHIVE || body.len() > MAX_ARCHIVE - offset {
            return Err(bad());
        }
        let (gap, rest) = tail
            .split_at_checked(offset.checked_sub(out.len()).ok_or_else(bad)?)
            .ok_or_else(bad)?;
        out.extend_from_slice(gap);
        out.extend_from_slice(body);
        tail = rest;
    }
    if out.len() + tail.len() > MAX_ARCHIVE {
        return Err(bad());
    }
    out.extend_from_slice(tail);
    if file_checksum(&out).as_slice() != &bytes[5..37] {
        return Err(bad());
    }
    Ok(out)
}
