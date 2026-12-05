//! Device-local, user-entered catalog URLs. Downloaded manifests are disposable.
use super::{Url, public_https_host};
use crate::{commands::CommandError, config_store, state::AppState};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::Path, sync::Mutex};

const FILE: &str = "marketplace-sources.json";
const OFFICIAL: &str = "https://octopusgarage.github.io/marketplace/catalog.json";
static WRITER: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Source {
    id: String,
    url: String,
}

fn valid_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes[14] == b'4'
        && b"89ab".contains(&bytes[19])
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(b),
        })
}

fn validate(rows: &[Source]) -> Result<(), CommandError> {
    let error = || CommandError::InvalidInput("Invalid marketplace source list".into());
    let mut ids = HashSet::new();
    let mut urls = HashSet::from([OFFICIAL]);
    if rows.len() > 8 {
        return Err(error());
    }
    for row in rows {
        let url = Url::parse(&row.url).map_err(|_| error())?;
        if !valid_id(&row.id)
            || !ids.insert(&row.id)
            || !urls.insert(&row.url)
            || row.url.len() > 2048
            || url.as_str() != row.url
            || public_https_host(&url).is_err()
            || !url.path().ends_with("/catalog.json")
        {
            return Err(error());
        }
    }
    Ok(())
}

fn read(path: &Path) -> Result<Option<Vec<Source>>, CommandError> {
    let rows: Option<Vec<Source>> = config_store::read_optional_json(path, 32768)?;
    if let Some(rows) = &rows {
        validate(rows)?;
    }
    Ok(rows)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Operation {
    Load,
    Import {
        sources: Vec<Source>,
    },
    Replace {
        expected: Vec<Source>,
        sources: Vec<Source>,
    },
}

struct PreparedUpdate {
    sources: Option<Vec<Source>>,
    write: Option<config_store::PreparedAccountWrite>,
}

fn prepare_update(path: &Path, operation: Operation) -> Result<PreparedUpdate, CommandError> {
    let previous = read(path)?;
    let next = match operation {
        Operation::Load => None,
        Operation::Import { sources } => previous.is_none().then_some(sources),
        Operation::Replace { expected, sources } => {
            if previous.as_ref() != Some(&expected) {
                return Err(CommandError::InvalidInput(
                    "Marketplace changed. Preview the link again.".into(),
                ));
            }
            Some(sources)
        }
    };
    let prepared = next
        .as_ref()
        .map(|rows| {
            validate(rows)?;
            config_store::prepare_account_write(path, rows)
        })
        .transpose()?;
    Ok(PreparedUpdate {
        sources: next.or(previous),
        write: prepared,
    })
}

#[tauri::command]
pub(crate) async fn marketplace_sources(
    app: tauri::State<'_, AppState>,
    owner: String,
    operation: Operation,
) -> Result<Option<Vec<Source>>, CommandError> {
    let app = app.inner().clone();
    let lease = app
        .session()
        .capture()
        .map_err(CommandError::Authorization)?;
    if lease.owner() != owner {
        return Err(CommandError::Authorization(
            "Marketplace owner changed".into(),
        ));
    }
    let revision = app.app_lock().authorization_revision()?;
    tokio::task::spawn_blocking(move || {
        let _writer = WRITER
            .lock()
            .map_err(|_| CommandError::Internal("Marketplace registry unavailable".into()))?;
        let path = config_store::with_account_lease(&app, &lease, FILE, |p| Ok(p.to_owned()))?;
        let update = prepare_update(&path, operation)?;
        config_store::with_account_lease(&app, &lease, FILE, |_| {
            app.app_lock().with_unchanged_revision(revision, || {
                if let Some(write) = update.write {
                    write.commit_durable()?;
                }
                Ok(update.sources)
            })
        })
    })
    .await
    .map_err(|_| CommandError::Internal("Marketplace registry worker stopped".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_import_is_once_only_and_replace_requires_the_previewed_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let initial = vec![Source {
            id: "a1234567-0123-4abc-8123-0123456789ab".into(),
            url: "https://team.example/catalog.json".into(),
        }];
        let load = prepare_update(&path, Operation::Load).unwrap();
        assert!(load.sources.is_none() && load.write.is_none());
        let import = prepare_update(
            &path,
            Operation::Import {
                sources: initial.clone(),
            },
        )
        .unwrap();
        assert!(!path.exists());
        import.write.unwrap().commit_durable().unwrap();
        let repeat = prepare_update(&path, Operation::Import { sources: vec![] }).unwrap();
        assert_eq!(repeat.sources.as_ref(), Some(&initial));
        assert!(repeat.write.is_none());
        assert!(
            prepare_update(
                &path,
                Operation::Replace {
                    expected: vec![],
                    sources: vec![]
                }
            )
            .is_err()
        );
        assert_eq!(read(&path).unwrap().as_ref(), Some(&initial));
        let replace = prepare_update(
            &path,
            Operation::Replace {
                expected: initial,
                sources: vec![],
            },
        )
        .unwrap();
        replace.write.unwrap().commit_durable().unwrap();
        assert_eq!(read(&path).unwrap(), Some(vec![]));
    }

    #[test]
    fn catalog_registry_preserves_user_input_and_rejects_corrupt_storage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert_eq!(read(&path).unwrap(), None);
        let source = Source {
            id: "a1234567-0123-4abc-8123-0123456789ab".into(),
            url: "https://team.example/catalog.json".into(),
        };
        config_store::prepare_account_write(&path, std::slice::from_ref(&source))
            .unwrap()
            .commit_durable()
            .unwrap();
        assert_eq!(read(&path).unwrap().unwrap(), vec![source.clone()]);
        assert!(validate(&[source.clone(), source.clone()]).is_err());
        assert!(
            validate(&[Source {
                url: OFFICIAL.into(),
                ..source.clone()
            }])
            .is_err()
        );
        assert!(
            validate(&[Source {
                url: "http://localhost/catalog.json".into(),
                ..source
            }])
            .is_err()
        );
        std::fs::write(&path, b"{").unwrap();
        assert!(read(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
    }
}
