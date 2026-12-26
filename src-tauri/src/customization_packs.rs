//! Device-local customization archives, available after authenticated identity observation.
mod archive;
mod personal;
use crate::{
    chat_commands::NodeState, commands::CommandError, device_profile::DeviceProfile,
    state::AppState,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

const MAX_ARCHIVE: usize = 12 * 1024 * 1024;
const MAX_CATALOG: usize = 256 * 1024;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Request {
    Personal {
        hash: Option<String>,
    },
    SavePersonal {
        expected: i64,
        catalog: Value,
        body: Option<String>,
    },
    Catalog,
    PendingIds,
    Get {
        id: String,
        payload: bool,
    },
    Replace {
        id: String,
        expected: Option<i64>,
        catalog: Value,
        archive: Option<String>,
        #[serde(default)]
        artwork: personal::Artwork,
    },
    FinishMigration,
}

fn storage_error(error: impl std::fmt::Display) -> CommandError {
    CommandError::Io(error.to_string())
}

const PENDING_IDS: &str = "SELECT id FROM packs INDEXED BY packs_pending_ids
    WHERE json_extract(catalog, '$.pending') = 1 ORDER BY id";

fn access(
    path: &Path,
    request: Request,
    authorize: impl FnOnce(Option<rusqlite::Transaction<'_>>) -> Result<(), CommandError>,
) -> Result<Value, CommandError> {
    let parent = path
        .parent()
        .ok_or_else(|| storage_error("invalid profile path"))?;
    let mut directory = std::fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    directory.create(parent).map_err(storage_error)?;
    let mut db = Connection::open(path).map_err(storage_error)?;
    db.execute_batch("PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS packs (id TEXT PRIMARY KEY, revision INTEGER NOT NULL, catalog TEXT NOT NULL, archive BLOB);
        CREATE TABLE IF NOT EXISTS migration (id INTEGER PRIMARY KEY);").map_err(storage_error)?;
    // Build once on first recovery. SQLite maintains this projection on
    // every catalog write, including edits from another window or older app.
    if matches!(request, Request::PendingIds) {
        db.execute_batch(
            "CREATE INDEX IF NOT EXISTS packs_pending_ids ON packs(id)
            WHERE json_extract(catalog, '$.pending') = 1",
        )
        .map_err(storage_error)?;
    }
    personal::setup(&db)?;
    archive::setup(&db)?;
    // Writers acquire SQLite's reader/writer exclusion before holding session
    // or app-lock authority. Commit never waits for an existing reader.
    let behavior = match request {
        Request::Personal { .. } | Request::Catalog | Request::PendingIds | Request::Get { .. } => {
            rusqlite::TransactionBehavior::Deferred
        }
        _ => rusqlite::TransactionBehavior::Exclusive,
    };
    let tx = db
        .transaction_with_behavior(behavior)
        .map_err(storage_error)?;
    let value = match request {
        Request::Personal { hash } => personal::read(&tx, hash)?,
        Request::SavePersonal {
            expected,
            catalog,
            body,
        } => {
            let changed = personal::save(&tx, expected, catalog, body)?;
            authorize(Some(tx))?;
            return Ok(json!(changed));
        }
        Request::PendingIds => {
            let mut query = tx.prepare(PENDING_IDS).map_err(storage_error)?;
            let ids = query
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(storage_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(storage_error)?;
            json!({"ids": ids, "migrated": migrated(&tx)?})
        }
        Request::Catalog => {
            let mut query = tx
                .prepare("SELECT catalog FROM packs ORDER BY id")
                .map_err(storage_error)?;
            let rows = query
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(storage_error)?
                .map(|row| {
                    serde_json::from_str::<Value>(&row.map_err(storage_error)?)
                        .map_err(storage_error)
                })
                .collect::<Result<Vec<_>, _>>()?;
            json!({"rows": rows, "migrated": migrated(&tx)?})
        }
        Request::Get { id, payload } => {
            let record = tx.query_row("SELECT revision, catalog, CASE WHEN ?2 THEN archive END FROM packs WHERE id=?1",
                params![id, payload], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<Vec<u8>>>(2)?)))
                .optional().map_err(storage_error)?;
            if let Some((revision, catalog, archive)) = record {
                let archive = archive
                    .map(|bytes| archive::restore(&tx, &id, bytes))
                    .transpose()?;
                let references = if payload {
                    personal::references(&tx, &id)?
                } else {
                    vec![]
                };
                let indexed = !payload
                    || tx
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM sticker_members WHERE pack=?1)",
                            [&id],
                            |r| r.get::<_, bool>(0),
                        )
                        .map_err(storage_error)?;
                json!({"record": {"indexed":indexed,"references":references,"revision": revision, "catalog": serde_json::from_str::<Value>(&catalog).map_err(storage_error)?, "archive": archive.map(|bytes| STANDARD.encode(bytes))}})
            } else {
                json!({"record": null, "migrated": migrated(&tx)?})
            }
        }
        request => {
            let changed = match request {
                Request::Replace {
                    id,
                    expected,
                    catalog,
                    archive,
                    artwork,
                } => {
                    let count = replace(&tx, &id, expected, catalog, archive)?;
                    if count != 0 {
                        personal::change_pack(&tx, &id, artwork)?;
                    }
                    count
                }
                Request::FinishMigration => tx
                    .execute("INSERT OR IGNORE INTO migration VALUES(1)", [])
                    .map_err(storage_error)?,
                _ => unreachable!(),
            };
            authorize(Some(tx))?;
            return Ok(json!(changed != 0));
        }
    };
    drop(tx);
    authorize(None)?;
    Ok(value)
}

fn replace(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    expected: Option<i64>,
    catalog: Value,
    archive: Option<String>,
) -> Result<usize, CommandError> {
    let encoded = catalog.to_string();
    let valid_pack = catalog.get("pack").is_some_and(|pack| match &archive {
        None => pack.is_null(),
        Some(_) => pack.get("id").and_then(Value::as_str) == Some(id),
    });
    if id.is_empty()
        || id.len() > 80
        || encoded.len() > MAX_CATALOG
        || !valid_pack
        || catalog.get("id").and_then(Value::as_str) != Some(id)
        || !catalog.get("sequence").is_some_and(Value::is_u64)
        || !catalog.get("pending").is_some_and(Value::is_boolean)
    {
        return Err(CommandError::InvalidInput(
            "invalid local pack catalog".into(),
        ));
    }
    let bytes = archive
        .map(|encoded| {
            if encoded.is_empty() || encoded.len() > MAX_ARCHIVE / 3 * 4 {
                return Err(CommandError::InvalidInput("invalid local pack size".into()));
            }
            STANDARD
                .decode(encoded)
                .map_err(|_| CommandError::InvalidInput("invalid local pack archive".into()))
        })
        .transpose()?;
    let changed=match expected {
        Some(revision) => tx.execute(
            "UPDATE packs SET revision=revision+1,catalog=?3,archive=NULL WHERE id=?1 AND revision=?2",
            params![id,revision,encoded],
        ),
        None => tx.execute(
            "INSERT INTO packs(id,revision,catalog,archive) VALUES(?1,1,?2,NULL) ON CONFLICT(id) DO NOTHING",
            params![id,encoded],
        ),
    }.map_err(storage_error)?;
    if changed != 0 {
        let data = if catalog["pack"]["kind"] == "sticker" {
            bytes.as_deref()
        } else {
            None
        };
        let split = archive::store(tx, id, data)?;
        if !split && let Some(raw) = bytes {
            tx.execute("UPDATE packs SET archive=?2 WHERE id=?1", params![id, raw])
                .map_err(storage_error)?;
        }
    }
    Ok(changed)
}

fn migrated(db: &Connection) -> Result<bool, CommandError> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM migration WHERE id=1)",
        [],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

#[tauri::command]
pub(crate) async fn local_pack_storage(
    owner: String,
    account: String,
    request: Request,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Value, CommandError> {
    let profile = DeviceProfile::capture(&app, &node, &owner, account)?;
    tokio::task::spawn_blocking(move || {
        access(
            &profile.directory.join("packs.sqlite"),
            request,
            |transaction| {
                profile.with_current(|| {
                    transaction.map_or(Ok(()), |tx| tx.commit().map_err(storage_error))
                })
            },
        )
    })
    .await
    .map_err(storage_error)?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(tx: Option<rusqlite::Transaction<'_>>) -> Result<(), CommandError> {
        tx.map(|tx| tx.commit())
            .transpose()
            .map(|_| ())
            .map_err(storage_error)
    }

    fn edit(expected: Option<i64>, sequence: u64, blob: Option<&str>) -> Request {
        Request::Replace {
            id: "offline.pack".into(),
            expected,
            catalog: json!({ "id": "offline.pack", "sequence": sequence, "pending": true, "pack": blob.map(|_| json!({"id":"offline.pack"})), "version": null }),
            artwork: Default::default(),
            archive: blob.map(|content| STANDARD.encode(content)),
        }
    }

    #[test]
    fn pending_ids_cover_existing_deletions_and_track_only_committed_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("packs.sqlite");
        let read = || access(&path, Request::PendingIds, commit).unwrap();
        access(&path, edit(None, 1, None), commit).unwrap();
        assert_eq!(read(), json!({"ids":["offline.pack"], "migrated":false}));
        access(&path, Request::FinishMigration, commit).unwrap();
        let ack = || {
            let mut request = edit(Some(1), 1, None);
            if let Request::Replace { catalog, .. } = &mut request {
                catalog["pending"] = json!(false);
            }
            request
        };
        assert!(access(&path, ack(), |_| Err(storage_error("retired"))).is_err());
        assert_eq!(read()["ids"], json!(["offline.pack"]));
        access(&path, ack(), commit).unwrap();
        assert_eq!(read(), json!({"ids":[], "migrated":true}));
        let db = Connection::open(&path).unwrap();
        let plan: String = db
            .query_row(&format!("EXPLAIN QUERY PLAN {PENDING_IDS}"), [], |row| {
                row.get(3)
            })
            .unwrap();
        assert!(plan.contains("packs_pending_ids"), "{plan}");
        assert_eq!(
            access(&path, edit(Some(1), 2, None), commit).unwrap(),
            json!(false)
        );
        assert_eq!(read()["ids"], json!([]));
        access(&path, edit(Some(2), 2, Some("new")), commit).unwrap();
        assert_eq!(read()["ids"], json!(["offline.pack"]));
    }

    #[test]
    fn shared_images_restore_exact_zip_bytes_and_release_only_after_last_pack() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("packs.sqlite");
        let first = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../site/market/packs/cats.zip"),
        )
        .unwrap();
        let mut second = first.clone();
        assert_eq!(second.split_off(first.len() - 2), [0, 0]);
        second.extend_from_slice(b"\x01\x00!");
        let write = |id: &str, data: Option<&[u8]>| Request::Replace {
            id: id.to_owned(),
            expected: data.is_none().then_some(1),
            catalog: json!({"id":id,"pack":data.map(|_|json!({"id":id,"kind":"sticker"})),"sequence":1,"pending":true}),
            archive: data.map(|b| STANDARD.encode(b)),
            artwork: Default::default(),
        };
        let read = |id: &str| {
            access(
                &path,
                Request::Get {
                    id: id.to_owned(),
                    payload: true,
                },
                commit,
            )
        };
        let count = || {
            Connection::open(&path)
                .unwrap()
                .query_row("SELECT COUNT(*) FROM sticker_zip_bodies", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
        };
        access(&path, write("a", Some(&first)), commit).unwrap();
        let unique = count();
        assert!(unique > 0);
        access(&path, write("b", Some(&second)), commit).unwrap();
        assert_eq!(count(), unique);
        assert_eq!(
            read("a").unwrap()["record"]["archive"],
            STANDARD.encode(&first)
        );
        assert!(access(&path, write("a", None), |_| Err(storage_error("retired"))).is_err());
        assert_eq!(
            read("a").unwrap()["record"]["archive"],
            STANDARD.encode(&first)
        );
        access(&path, write("a", None), commit).unwrap();
        assert_eq!(
            read("b").unwrap()["record"]["archive"],
            STANDARD.encode(&second)
        );
        let db = Connection::open(&path).unwrap();
        db.execute(
            "UPDATE sticker_zip_parts SET offset=-offset WHERE pack='b'",
            [],
        )
        .unwrap();
        assert!(read("b").is_err());
        db.execute(
            "UPDATE sticker_zip_parts SET offset=-offset WHERE pack='b'",
            [],
        )
        .unwrap();
        drop(db);
        Connection::open(&path)
            .unwrap()
            .execute("UPDATE sticker_zip_bodies SET body=x'01'", [])
            .unwrap();
        assert!(read("b").is_err());
        access(&path, write("b", None), commit).unwrap();
        assert_eq!(count(), 0);
    }

    #[test]
    fn personal_artwork_shares_pack_bytes_and_survives_atomic_detach() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("packs.sqlite");
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(1, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let bytes = png.into_inner();
        let hash = hex::encode(mesh_talk_core::file::file_checksum(&bytes));
        let name = format!(
            "mt-sticker-v1-{}.png",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("pack:cats:wave\n👋")
        );
        let catalog = json!({"rows":[{"hash":hash,"rank":1,"name":name,"mime":"image/png","size":bytes.len()}]});
        let save = |body: String| Request::SavePersonal {
            expected: 0,
            catalog: catalog.clone(),
            body: Some(body),
        };
        let read = || {
            access(
                &path,
                Request::Personal {
                    hash: Some(hash.clone()),
                },
                commit,
            )
            .unwrap()
        };
        assert!(access(&path, save(STANDARD.encode("bad")), commit).is_err());
        assert!(
            access(&path, save(STANDARD.encode(&bytes)), |_| Err(
                storage_error("retired")
            ))
            .is_err()
        );
        assert_eq!(
            access(&path, save(STANDARD.encode(&bytes)), commit).unwrap(),
            true
        );
        assert_eq!(
            access(&path, save(STANDARD.encode(&bytes)), commit).unwrap(),
            false
        );
        assert_eq!(read()["body"], STANDARD.encode(&bytes));
        let mut install = edit(None, 1, Some("archive"));
        if let Request::Replace { artwork, .. } = &mut install {
            *artwork = serde_json::from_value(json!({"index":{(hash.clone()):"wave"}})).unwrap();
        }
        access(&path, install, commit).unwrap();
        assert!(read()["body"].is_null());
        assert_eq!(read()["member"], "wave");
        assert!(access(&path, edit(Some(1), 2, None), commit).is_err());
        assert_eq!(read()["pack"], "offline.pack");
        let mut remove = edit(Some(1), 2, None);
        if let Request::Replace { artwork, .. } = &mut remove {
            *artwork =
                serde_json::from_value(json!({"release":{(hash.clone()):STANDARD.encode(&bytes)}}))
                    .unwrap();
        }
        access(&path, remove, commit).unwrap();
        assert_eq!(read()["body"], STANDARD.encode(&bytes));
        let mut removed = catalog.clone();
        removed["rows"][0]["rank"] = Value::Null;
        removed["rows"][0]["undo"] = json!({"rank":1,"recent":null,"until":1000});
        for (expected, catalog) in [(1, removed), (2, catalog)] {
            access(
                &path,
                Request::SavePersonal {
                    expected,
                    catalog,
                    body: None,
                },
                commit,
            )
            .unwrap();
            assert_eq!(read()["body"], STANDARD.encode(&bytes));
        }
        access(
            &path,
            Request::SavePersonal {
                expected: 3,
                catalog: json!({"rows":[]}),
                body: None,
            },
            commit,
        )
        .unwrap();
        assert!(access(&path, Request::Personal { hash: Some(hash) }, commit).is_err());
    }

    #[test]
    fn reopen_retains_latest_offline_edit_and_rejects_stale_import_and_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("packs.sqlite");
        let read = || {
            access(
                &path,
                Request::Get {
                    id: "offline.pack".into(),
                    payload: true,
                },
                commit,
            )
            .unwrap()["record"]
                .clone()
        };
        assert_eq!(
            access(&path, edit(None, 1, Some("first")), commit).unwrap(),
            true
        );
        assert_eq!(
            access(&path, edit(Some(1), 2, Some("replacement")), commit).unwrap(),
            true
        );
        assert_eq!(read()["archive"], STANDARD.encode("replacement"));
        assert!(
            access(&path, edit(Some(2), 3, None), |_| Err(
                CommandError::Authorization("owner changed".into())
            ))
            .is_err()
        );
        assert_eq!(read()["revision"], 2);
        assert_eq!(access(&path, edit(Some(2), 3, None), commit).unwrap(), true);
        assert_eq!(
            access(&path, edit(None, 1, Some("legacy")), commit).unwrap(),
            false
        );
        assert_eq!(
            access(&path, edit(Some(1), 1, Some("stale")), commit).unwrap(),
            false
        );
        assert!(
            access(&path, Request::FinishMigration, |_| Err(storage_error(
                "interrupted"
            )))
            .is_err()
        );
        assert_eq!(
            access(&path, Request::Catalog, commit).unwrap()["migrated"],
            false
        );
        access(&path, Request::FinishMigration, commit).unwrap();
        for _ in 0..2 {
            assert_eq!(read()["archive"], Value::Null);
            let catalog = access(&path, Request::Catalog, commit).unwrap();
            assert_eq!(catalog["migrated"], true);
            assert_eq!(catalog["rows"][0]["sequence"], 3);
            assert_eq!(catalog["rows"][0]["pending"], true);
        }
    }
}
