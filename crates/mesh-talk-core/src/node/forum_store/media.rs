use super::*;
use mesh_talk_protocol::forum::{self, ForumImage, image_manifest};
use sha2::{Digest, Sha256};

const MAX_STORED_BYTES: i64 = 96 * 1024 * 1024;

pub(super) fn body_charge(body: &str) -> usize {
    body.len()
        + image_manifest(body)
            .unwrap_or_default()
            .iter()
            .map(|i| i.bytes as usize)
            .sum::<usize>()
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS nearby_forum_image(
      digest BLOB PRIMARY KEY, data BLOB NOT NULL, size INTEGER NOT NULL) WITHOUT ROWID;
      CREATE INDEX IF NOT EXISTS nearby_forum_image_charge ON nearby_forum_image(size);
      CREATE TABLE IF NOT EXISTS nearby_forum_image_use(
      body TEXT NOT NULL, digest BLOB NOT NULL, PRIMARY KEY(body,digest)) WITHOUT ROWID;
      CREATE INDEX IF NOT EXISTS nearby_forum_image_reverse ON nearby_forum_image_use(digest);
      CREATE TABLE IF NOT EXISTS nearby_forum_image_owner(body TEXT PRIMARY KEY, refs INTEGER NOT NULL) WITHOUT ROWID;
      CREATE TRIGGER IF NOT EXISTS nearby_forum_image_release AFTER DELETE ON nearby_forum_image_use
      BEGIN DELETE FROM nearby_forum_image WHERE digest=OLD.digest AND NOT EXISTS
        (SELECT 1 FROM nearby_forum_image_use WHERE digest=OLD.digest); END;
      CREATE TRIGGER IF NOT EXISTS nearby_forum_body_release AFTER DELETE ON nearby_forum_image_owner
      BEGIN DELETE FROM nearby_forum_image_use WHERE body=OLD.body; END;")?;
    for table in [
        "nearby_forum_original",
        "nearby_forum_op",
        "nearby_forum_reader",
        "nearby_forum_favorite",
    ] {
        if !db.column_exists(None, table, "markdown")? {
            db.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN markdown INTEGER NOT NULL DEFAULT 0"
            ))?;
        }
        let acquire = "INSERT INTO nearby_forum_image_owner(body,refs) VALUES(NEW.body,1) ON CONFLICT(body) DO UPDATE SET refs=refs+1;";
        let release = "UPDATE nearby_forum_image_owner SET refs=refs-1 WHERE body=OLD.body;
            DELETE FROM nearby_forum_image_owner WHERE body=OLD.body AND refs=0;";
        db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS {table}_media_added AFTER INSERT ON {table}
          WHEN NEW.markdown AND NEW.body IS NOT NULL BEGIN {acquire} END;
          CREATE TRIGGER IF NOT EXISTS {table}_media_removed AFTER DELETE ON {table}
          WHEN OLD.markdown AND OLD.body IS NOT NULL BEGIN {release} END;
          CREATE TRIGGER IF NOT EXISTS {table}_media_changed_add AFTER UPDATE OF body,markdown ON {table}
          WHEN (NEW.body IS NOT OLD.body OR NOT OLD.markdown) AND NEW.markdown AND NEW.body IS NOT NULL BEGIN {acquire} END;
          CREATE TRIGGER IF NOT EXISTS {table}_media_changed_del AFTER UPDATE OF body,markdown ON {table}
          WHEN (NEW.body IS NOT OLD.body OR NOT NEW.markdown) AND OLD.markdown AND OLD.body IS NOT NULL BEGIN {release} END;"))?;
    }
    Ok(())
}

pub(super) fn validate_image(image: &ForumImage, data: &[u8]) -> Result<()> {
    if !data.starts_with(&[0xff, 0xd8])
        || !data.ends_with(&[0xff, 0xd9])
        || data.len() != image.bytes as usize
        || <[u8; 32]>::from(Sha256::digest(data)) != image.digest
    {
        return Err(LogError::CorruptId);
    }
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|_| reject("Invalid or oversized forum JPEG"))?;
    Ok(())
}

impl ForumStore {
    pub(crate) fn install_replica_images_on(
        &self,
        db: &Connection,
        body: &str,
        images: &[Vec<u8>],
    ) -> Result<()> {
        let manifest = image_manifest(body).ok_or(LogError::CorruptId)?;
        if images.len() != manifest.len() {
            return Err(LogError::CorruptId);
        }
        if images.is_empty() {
            return Ok(());
        }
        let mut stored: i64 = db.query_row(
            "SELECT coalesce(sum(size),0) FROM nearby_forum_image",
            [],
            |r| r.get(0),
        )?;
        for (image, data) in manifest.iter().zip(images) {
            validate_image(image, data)?;
            let inserted = db.execute(
                "INSERT OR IGNORE INTO nearby_forum_image(digest,data,size) VALUES(?1,?2,?3)",
                params![image.digest, data, image.bytes],
            )?;
            stored += inserted as i64 * i64::from(image.bytes);
            if stored > MAX_STORED_BYTES {
                return Err(reject("Forum image storage is full"));
            }
            db.execute(
                "INSERT OR IGNORE INTO nearby_forum_image_use(body,digest) VALUES(?1,?2)",
                params![body, image.digest],
            )?;
        }
        Ok(())
    }

    pub(crate) fn replica_images(&self, body: &str) -> Result<Vec<Vec<u8>>> {
        let images = image_manifest(body).ok_or(LogError::CorruptId)?;
        if images.is_empty() {
            return Ok(vec![]);
        }
        self.read(|db| {
            images
                .iter()
                .map(|image| {
                    Ok(db.query_row(
                        "SELECT data FROM nearby_forum_image WHERE digest=?1 AND size=?2",
                        params![image.digest, image.bytes],
                        |r| r.get(0),
                    )?)
                })
                .collect()
        })
    }

    pub(crate) fn original_image_chunk(
        &self,
        id: [u8; 16],
        revision: u64,
        digest: &[u8; 32],
        offset: u32,
    ) -> Result<Option<Vec<u8>>> {
        self.read(|db| {
            let Some((summary, Some(body))) = self.original_on(db, id)? else {
                return Ok(None);
            };
            if summary.certificate.device_ed25519_pub != self.device && !self.hosting_on(db)? {
                return Ok(None);
            }
            if summary.revision != revision
                || !(offset as usize).is_multiple_of(forum::IMAGE_CHUNK_BYTES)
                || !forum::signed_image_manifest(&summary, &body)
                    .unwrap_or_default()
                    .iter()
                    .any(|i| &i.digest == digest && offset < i.bytes)
            {
                return Ok(None);
            }
            Ok(db
                .query_row(
                    "SELECT substr(data,?2,?3) FROM nearby_forum_image WHERE digest=?1",
                    params![digest, offset + 1, forum::IMAGE_CHUNK_BYTES as i64],
                    |r| r.get(0),
                )
                .optional()?)
        })
    }
}
