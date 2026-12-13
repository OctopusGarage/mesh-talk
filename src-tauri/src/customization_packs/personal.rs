//! Account-local sticker ownership. A saved image is backed either by a current
//! pack member or by a private blob. Both transitions commit with the pack edit.
use super::*;
use mesh_talk_core::file::{file_checksum, sticker};
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize, Default)]
pub(crate) struct Artwork {
    #[serde(default)]
    index: BTreeMap<String, String>,
    #[serde(default)]
    release: BTreeMap<String, String>,
}

pub(super) fn setup(db: &Connection) -> Result<(), CommandError> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS sticker_library (id INTEGER PRIMARY KEY,revision INTEGER NOT NULL,catalog TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS sticker_assets (hash TEXT PRIMARY KEY,body BLOB);
    CREATE TABLE IF NOT EXISTS sticker_members (pack TEXT,hash TEXT,member TEXT,PRIMARY KEY(pack,hash));
    CREATE INDEX IF NOT EXISTS sticker_by_hash ON sticker_members(hash);").map_err(storage_error)
}

fn invalid() -> CommandError {
    CommandError::InvalidInput("Invalid personal sticker data".into())
}

fn decode(hash: &str, data: &str) -> Result<Vec<u8>, CommandError> {
    if data.len() > sticker::MAX_STICKER_BYTES * 4 / 3 {
        return Err(invalid());
    }
    let bytes = STANDARD.decode(data).map_err(|_| invalid())?;
    if bytes.is_empty() || hex::encode(file_checksum(&bytes)) != hash {
        return Err(invalid());
    }
    Ok(bytes)
}

pub(super) fn references(db: &Connection, id: &str) -> Result<Vec<String>, CommandError> {
    let mut stmt = db
        .prepare(
            "SELECT m.hash FROM sticker_members m JOIN sticker_assets a ON a.hash=m.hash
         WHERE m.pack=?1 AND a.body IS NULL",
        )
        .map_err(storage_error)?;
    stmt.query_map([id], |r| r.get(0))
        .map_err(storage_error)?
        .collect::<Result<_, _>>()
        .map_err(storage_error)
}

pub(super) fn change_pack(db: &Connection, id: &str, art: Artwork) -> Result<(), CommandError> {
    if art.index.len() > 100 || art.release.len() > 100 {
        return Err(invalid());
    }
    let old = references(db, id)?;
    db.execute("DELETE FROM sticker_members WHERE pack=?1", [id])
        .map_err(storage_error)?;
    for (hash, member) in art.index {
        if hash.len() != 64 || member.len() > 40 || member.is_empty() {
            return Err(invalid());
        }
        db.execute(
            "INSERT INTO sticker_members VALUES(?1,?2,?3)",
            params![id, hash, member],
        )
        .map_err(storage_error)?;
        db.execute(
            "UPDATE sticker_assets SET body=NULL WHERE hash=?1 AND body IS NOT NULL",
            [&hash],
        )
        .map_err(storage_error)?;
    }
    for hash in old {
        if !backed(db, &hash)? {
            let bytes = decode(&hash, art.release.get(&hash).ok_or_else(invalid)?)?;
            db.execute(
                "UPDATE sticker_assets SET body=?2 WHERE hash=?1",
                params![hash, bytes],
            )
            .map_err(storage_error)?;
        }
    }
    Ok(())
}
fn backed(db: &Connection, hash: &str) -> Result<bool, CommandError> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sticker_members WHERE hash=?1)",
        [hash],
        |r| r.get(0),
    )
    .map_err(storage_error)
}
pub(super) fn read(db: &Connection, hash: Option<String>) -> Result<Value, CommandError> {
    if let Some(hash) = hash {
        return db.query_row("SELECT a.body,m.pack,m.member FROM sticker_assets a LEFT JOIN sticker_members m ON m.hash=a.hash WHERE a.hash=?1 LIMIT 1",[hash],|r|{
            Ok(json!({"body":r.get::<_,Option<Vec<u8>>>(0)?.map(|b|STANDARD.encode(b)), "pack":r.get::<_,Option<String>>(1)?, "member":r.get::<_,Option<String>>(2)?}))
        }).map_err(storage_error);
    }
    let row = db
        .query_row(
            "SELECT revision,catalog FROM sticker_library WHERE id=1",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(storage_error)?;
    if let Some((revision, catalog)) = row {
        Ok(
            json!({"revision":revision,"catalog":serde_json::from_str::<Value>(&catalog).map_err(storage_error)?}),
        )
    } else {
        Ok(json!({"revision":0,"catalog":{"rows":[],"selected":null}}))
    }
}

pub(super) fn save(
    db: &Connection,
    expected: i64,
    catalog: Value,
    body: Option<String>,
) -> Result<bool, CommandError> {
    let encoded = catalog.to_string();
    let rows = catalog["rows"].as_array().ok_or_else(invalid)?;
    if encoded.len() > 2 * 1024 * 1024 || rows.len() > 2048 {
        return Err(invalid());
    }
    let changed = if expected == 0 {
        db.execute(
            "INSERT OR IGNORE INTO sticker_library VALUES(1,1,?1)",
            [&encoded],
        )
    } else {
        db.execute(
            "UPDATE sticker_library SET revision=revision+1,catalog=?2 WHERE id=1 AND revision=?1",
            params![expected, encoded],
        )
    }
    .map_err(storage_error)?;
    if changed == 0 {
        return Ok(false);
    }
    let mut old = db
        .prepare("SELECT hash FROM sticker_assets")
        .map_err(storage_error)?
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(storage_error)?
        .collect::<Result<HashSet<_>, _>>()
        .map_err(storage_error)?;
    let mut seen = HashSet::new();
    let mut total = 0;
    let mut body = body;
    for row in rows {
        let hash = row["hash"].as_str().ok_or_else(invalid)?;
        if hash.len() != 64 || !seen.insert(hash) || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let undo = &row["undo"];
        if !undo.is_null()
            && (!row["rank"].is_null() || undo["rank"].is_null() || !undo["until"].is_u64())
        {
            return Err(invalid());
        }
        for value in [&row["rank"], &row["recent"], &undo["rank"], &undo["recent"]] {
            if !value.is_null()
                && !value
                    .as_f64()
                    .is_some_and(|n| n > 0.0 && n <= 9_007_199_254_740_991.0)
            {
                return Err(invalid());
            }
        }
        if !row["tag"].is_null()
            && !row["tag"]
                .as_str()
                .is_some_and(|tag| tag.chars().count() <= 80 && !tag.chars().any(char::is_control))
        {
            return Err(invalid());
        }
        if row["rank"].is_null() && row["recent"].is_null() && row["undo"].is_null() {
            continue;
        }
        let name = row["name"].as_str().ok_or_else(invalid)?;
        let mime = row["mime"].as_str().ok_or_else(invalid)?;
        let size = row["size"].as_u64().ok_or_else(invalid)?;
        if !sticker::valid_manifest(name, mime, size, true) {
            return Err(invalid());
        }
        total += size;
        if total > 256 * 1024 * 1024 {
            return Err(invalid());
        }
        if old.remove(hash) {
            continue;
        }
        let bytes = decode(hash, &body.take().ok_or_else(invalid)?)?;
        if bytes.len() as u64 != size {
            return Err(invalid());
        }
        sticker::validate_image(name, mime, &bytes).map_err(CommandError::InvalidInput)?;
        let blob = if backed(db, hash)? { None } else { Some(bytes) };
        db.execute(
            "INSERT INTO sticker_assets VALUES(?1,?2)",
            params![hash, blob],
        )
        .map_err(storage_error)?;
    }
    for hash in old {
        db.execute("DELETE FROM sticker_assets WHERE hash=?1", [hash])
            .map_err(storage_error)?;
    }
    Ok(true)
}
