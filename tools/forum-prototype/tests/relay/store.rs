use super::model::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub id: Id,
    pub control: bool,
}

impl From<&Object> for Offer {
    fn from(o: &Object) -> Self {
        Self {
            id: o.id(),
            control: o.terminal(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keep {
    Cache,
    Private,
    Relay,
}

pub struct Store {
    pub device: Device,
    pub topic: Topic,
    pub db: Connection,
    pub slots: u32,
    pub pins: u32,
}

impl Store {
    pub fn open(path: &Path, device: Device, topic: Topic) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS profile (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1), binding BLOB NOT NULL,
                revision INTEGER DEFAULT 0, head BLOB, grant_proof BLOB,
                used INTEGER DEFAULT 0, pinned INTEGER DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS objects (
                id BLOB PRIMARY KEY, post INTEGER NOT NULL, packet BLOB NOT NULL,
                authored INTEGER NOT NULL, saved INTEGER DEFAULT 0, relay INTEGER DEFAULT 0,
                CHECK(relay <= saved)
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS proofs (
                id BLOB PRIMARY KEY, post INTEGER NOT NULL, packet BLOB NOT NULL,
                provide INTEGER NOT NULL, publish_post INTEGER NOT NULL
            ) WITHOUT ROWID;
            CREATE TRIGGER IF NOT EXISTS add_object AFTER INSERT ON objects BEGIN
                UPDATE profile SET used=used+1, pinned=pinned+new.saved;
            END;
            CREATE TRIGGER IF NOT EXISTS remove_object AFTER DELETE ON objects BEGIN
                UPDATE profile SET used=used-1, pinned=pinned-old.saved;
            END;
            CREATE TRIGGER IF NOT EXISTS change_pin AFTER UPDATE OF saved ON objects
                WHEN old.saved!=new.saved BEGIN
                UPDATE profile SET pinned=pinned+new.saved-old.saved;
            END;
            CREATE TRIGGER IF NOT EXISTS add_proof AFTER INSERT ON proofs WHEN NOT new.post BEGIN
                UPDATE profile SET used=used+1;
            END;",
        )?;
        let binding = encode(&(device, topic));
        db.execute(
            "INSERT OR IGNORE INTO profile(singleton,binding) VALUES(1,?)",
            [&binding],
        )?;
        if db.query_row("SELECT binding FROM profile", [], |r| {
            r.get::<_, Vec<u8>>(0)
        })? != binding
        {
            return Err(Error::Denied);
        }
        Ok(Self {
            device,
            topic,
            db,
            slots: 256,
            pins: 128,
        })
    }

    pub fn grant(&self) -> Result<Option<Id>> {
        let proof: Option<Vec<u8>> =
            self.db
                .query_row("SELECT grant_proof FROM profile", [], |r| r.get(0))?;
        Ok(proof.map(|bytes| digest(&bytes)))
    }

    pub fn closed(&self) -> Result<bool> {
        closed(&self.db)
    }

    pub fn read(&self, offer: Offer) -> Result<Option<Object>> {
        let sql = if offer.control {
            "SELECT packet FROM proofs WHERE id=?"
        } else {
            "SELECT packet FROM objects WHERE id=?"
        };
        let bytes: Option<Vec<u8>> = self
            .db
            .query_row(sql, [offer.id], |r| r.get(0))
            .optional()?;
        bytes.map(|b| decode(&b)).transpose()
    }

    pub fn has(&self, offer: Offer) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM proofs WHERE id=?1) OR
                    (?2=0 AND EXISTS(SELECT 1 FROM objects WHERE id=?1))",
            params![offer.id, offer.control],
            |r| r.get(0),
        )?)
    }

    pub fn catalog(&self, scope: Scope) -> Result<Vec<Offer>> {
        self.range(scope, [0; 32], [255; 32], -1)
    }

    pub fn range(&self, scope: Scope, low: Id, high: Id, limit: i64) -> Result<Vec<Offer>> {
        if let Scope::Comments(id) = scope
            && self.grant()? != Some(id)
        {
            return Err(Error::Denied);
        }
        // A withdrawal can also reach a comment-only peer with the matching grant.
        let mut query = self.db.prepare_cached(
            "SELECT id,1 AS terminal FROM proofs
             WHERE id BETWEEN ?3 AND ?4 AND
                ((?1=1 AND publish_post) OR (?1=0 AND provide AND (post OR NOT ?2)))
             UNION ALL
             SELECT id,0 FROM objects WHERE id BETWEEN ?3 AND ?4
               AND post=?1 AND NOT ?2 AND (authored OR relay)
               AND (NOT post OR id=(SELECT head FROM profile))
             ORDER BY terminal DESC,id ASC LIMIT ?5",
        )?;
        Ok(query
            .query_map(
                params![scope == Scope::Post, self.closed()?, low, high, limit],
                |r| {
                    Ok(Offer {
                        id: r.get(0)?,
                        control: r.get(1)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn keep(&mut self, id: Id, keep: Keep) -> Result<bool> {
        self.keep_many(&[id], keep)
    }

    pub fn keep_many(&mut self, ids: &[Id], keep: Keep) -> Result<bool> {
        let tx = self.db.transaction()?;
        let mut changed = false;
        for &id in ids {
            changed |= Self::choose(&tx, id, keep, self.pins)?;
        }
        tx.commit()?;
        Ok(changed)
    }

    fn choose(tx: &Connection, id: Id, keep: Keep, pins: u32) -> Result<bool> {
        let row = tx
            .query_row(
                "SELECT packet,saved,relay,post AND id!=(SELECT head FROM profile)
             FROM objects WHERE id=? AND NOT authored",
                [id],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or(Error::Denied)?;
        let (bytes, saved, relay, obsolete) = row;
        let next = (keep != Keep::Cache, keep == Keep::Relay);
        if (saved, relay) == next {
            return Ok(false);
        }
        if next.1 && (obsolete || closed(tx)? || !decode::<Object>(&bytes)?.permitted()) {
            return Err(Error::Denied);
        }
        if !saved
            && next.0
            && tx.query_row("SELECT pinned FROM profile", [], |r| r.get::<_, u32>(0))? >= pins
        {
            return Err(Error::Full);
        }
        tx.execute(
            "UPDATE objects SET saved=?,relay=? WHERE id=?",
            params![next.0, next.1, id],
        )?;
        Ok(relay != next.1)
    }

    pub fn clear_cache(&mut self) -> Result<usize> {
        Ok(self
            .db
            .execute("DELETE FROM objects WHERE NOT (authored OR saved)", [])?)
    }

    // A page is validated before opening a writer. A failed page never supplies coverage.
    pub fn apply(&mut self, supplier: Device, items: &[Object]) -> Result<()> {
        if supplier == self.device && self.closed()? {
            return Err(Error::Denied);
        }
        let grant = self.grant()?;
        for o in items {
            o.verify(self.topic, grant, supplier)?;
            if supplier == self.device && o.header.author != self.device {
                return Err(Error::Denied);
            }
        }
        let tx = self.db.transaction()?;
        for o in items {
            let local = supplier == self.device;
            let id = o.id();
            let post = o.post_revision().is_some();
            let known = tx
                .query_row(
                    "SELECT authored OR relay FROM objects WHERE id=?",
                    [id],
                    |r| r.get::<_, bool>(0),
                )
                .optional()?;
            let terminal: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM proofs WHERE id=?)",
                [id],
                |r| r.get(0),
            )?;
            if terminal || closed(&tx)? || (!o.terminal() && known.is_some()) {
                continue;
            }
            // Every admitted live slot can be replaced by its proof at capacity.
            // A single independent slot is reserved for a topic withdrawal.
            if !(known.is_some() || post && o.terminal()) {
                let used = tx.query_row("SELECT used FROM profile", [], |r| r.get::<_, u32>(0))?;
                if used >= self.slots {
                    return Err(Error::Full);
                }
            }
            if o.terminal() {
                let mut provide = local || known == Some(true);
                let mut publish_post = false;
                if post {
                    publish_post = local || tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM objects WHERE post AND (authored OR relay))",
                        [], |r| r.get::<_,bool>(0))?;
                    provide |= tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM objects WHERE authored OR relay)",
                        [],
                        |r| r.get::<_, bool>(0),
                    )?;
                    tx.execute("UPDATE objects SET relay=0 WHERE relay", [])?;
                    tx.execute("DELETE FROM objects WHERE NOT (authored OR saved)", [])?;
                } else {
                    tx.execute("DELETE FROM objects WHERE id=?", [id])?;
                }
                tx.execute(
                    "INSERT INTO proofs VALUES(?,?,?,?,?)",
                    params![id, post, encode(o), provide, publish_post],
                )?;
                continue;
            }
            if let (Some(revision), Data::Post { grant, .. }) = (o.post_revision(), &o.data) {
                let (current, head) =
                    tx.query_row("SELECT revision,head FROM profile", [], |r| {
                        Ok((r.get::<_, u32>(0)?, r.get::<_, Option<Id>>(1)?))
                    })?;
                if revision < current {
                    continue;
                }
                if revision == current && head != Some(id) {
                    return Err(Error::Invalid);
                }
                if revision > current {
                    tx.execute("UPDATE objects SET relay=0 WHERE post AND relay", [])?;
                    tx.execute(
                        "UPDATE profile SET revision=?,head=?,grant_proof=?",
                        params![revision, id, grant],
                    )?;
                }
            }
            tx.execute(
                "INSERT INTO objects(id,post,packet,authored) VALUES(?,?,?,?)",
                params![id, post, encode(o), local],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn closed(db: &Connection) -> Result<bool> {
    Ok(
        db.query_row("SELECT EXISTS(SELECT 1 FROM proofs WHERE post)", [], |r| {
            r.get(0)
        })?,
    )
}
