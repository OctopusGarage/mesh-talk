//! Opt-in, same-OS-user Apple translation. No messaging or online authority.
use super::{AppState, native};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    path::Path,
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::{UnixListener, UnixStream},
    time::timeout,
};

const BROWSER_INSTALLED_ONLY: u8 = 3;
const LIMIT: usize = 32768;

pub(crate) fn start(app: &AppState) {
    if std::env::var_os("MESH_TALK_CHROME").as_deref() != Some("1".as_ref()) {
        return;
    }
    let Some(home) = crate::user_home_dir().filter(|p| p.is_absolute()) else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let dir = home.join(".mesh-talk-chrome");
        let Ok(Ok(lock)) = tokio::task::spawn_blocking(move || prepare(&dir)).await else {
            return;
        };
        let Ok(listener) = UnixListener::bind(home.join(".mesh-talk-chrome/apple.sock")) else {
            return;
        };
        // One active request. Keep the directory lock for the listener lifetime.
        while let Ok((mut stream, _)) = listener.accept().await {
            if stream.peer_cred().is_ok_and(|cred| cred.uid() == lock.1) {
                let _ = timeout(
                    Duration::from_secs(20),
                    serve(&app, &mut stream, |text| {
                        native::translate(text, "zh-Hans".into(), BROWSER_INSTALLED_ONLY, false)
                    }),
                )
                .await;
            }
        }
    });
}

fn prepare(dir: &Path) -> io::Result<(File, u32)> {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let meta = dir.symlink_metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let lock = File::open(dir)?;
    lock.try_lock().map_err(io::Error::from)?;
    let socket = dir.join("apple.sock");
    if socket
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_socket())
    {
        fs::remove_file(socket)?;
    }
    Ok((lock, meta.uid()))
}

#[derive(serde::Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Status { version: u8 },
    Translate { version: u8, text: String },
}

async fn serve<F: Future<Output = (i32, String)>>(
    app: &AppState,
    socket: &mut UnixStream,
    translate: impl FnOnce(String) -> F,
) -> io::Result<()> {
    let lease = app.session().capture();
    let revision = app.app_lock().authorization_revision();
    let read = async {
        let len = socket.read_u32_le().await? as usize;
        if len == 0 || len > LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut buf = vec![0; len];
        socket.read_exact(&mut buf).await?;
        Ok::<_, io::Error>(buf)
    };
    let buf = timeout(Duration::from_secs(1), read).await??;
    socket.writable().await?;
    let current = |commit: &mut dyn FnMut()| {
        let (Ok(lease), Ok(revision)) = (&lease, &revision) else {
            return false;
        };
        matches!(
            app.session()
                .matching(lease, |_| app.app_lock().with_unchanged_revision(
                    *revision,
                    || {
                        commit();
                        Ok(())
                    }
                )),
            Ok(Ok(()))
        )
    };
    let status = |state: &str| json!({"version":1,"type":"status","state":state});
    let error = |code: &str| json!({"version":1,"type":"error","code":code});
    let reply = match serde_json::from_slice(&buf) {
        Ok(Request::Status { version: 1 }) => status(if !current(&mut || {}) {
            "locked"
        } else if native::available() {
            "ready"
        } else {
            "unconfigured"
        }),
        Ok(Request::Translate { version: 1, text })
            if !text.trim().is_empty()
                && !text.contains('\0')
                && text.len() <= 16000
                && text.chars().count() <= 4000 =>
        {
            if !current(&mut || {}) {
                return send(socket, error("locked"));
            }
            let mut extra = [0; 1];
            let result = tokio::select! {
                biased;
                _ = socket.read(&mut extra) => return Ok(()),
                result = translate(text) => result,
            };
            match result {
                (0, text) if !text.is_empty() => json!({"version":1,"type":"result","text":text}),
                (1, _) => error("sameLanguage"),
                (2, _) => error("missingPack"),
                (4, _) => error("unsupported"),
                _ => error("unavailable"),
            }
        }
        _ => return send(socket, error("invalid")),
    };
    socket.writable().await?;
    let mut result = Ok(());
    let bytes = frame(&reply)?;
    if !current(&mut || result = write(socket, &bytes)) {
        return send(
            socket,
            if reply["type"] == "status" {
                status("locked")
            } else {
                error("locked")
            },
        );
    }
    result
}

fn frame(value: &Value) -> io::Result<Vec<u8>> {
    let body = serde_json::to_vec(value)?;
    if body.len() > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = (body.len() as u32).to_le_bytes().to_vec();
    bytes.extend(body);
    Ok(bytes)
}
fn send(socket: &UnixStream, value: Value) -> io::Result<()> {
    write(socket, &frame(&value)?)
}
fn write(socket: &UnixStream, bytes: &[u8]) -> io::Result<()> {
    if socket.try_write(bytes)? != bytes.len() {
        return Err(io::ErrorKind::WriteZero.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    fn fixture() -> AppState {
        let root = tempfile::tempdir().unwrap();
        let app = AppState::new(crate::services::auth_service::AuthService::new(
            std::sync::Arc::new(mesh_talk_core::identity::manager::IdentityManager::new(
                mesh_talk_core::storage::file_manager::FileManager::new(root.path().to_owned()),
            )),
        ));
        app.session().set(
            "token".into(),
            crate::services::user::User {
                user_id: "alice".into(),
                account_login_name: None,
                name: "alice".into(),
                display_name: "Alice".into(),
                address: String::new(),
                created_at: 0,
                last_seen: 0,
                is_online: true,
            },
            "pw".into(),
        );
        app
    }

    async fn exchange(app: &AppState, request: Value, retire: bool) -> Value {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        client.write_all(&frame(&request).unwrap()).await.unwrap();
        serve(app, &mut server, |text| async move {
            assert_eq!(text, "Hello");
            if retire {
                app.session().clear();
            }
            (0, "你好".into())
        })
        .await
        .unwrap();
        drop(server);
        let size = client.read_u32_le().await.unwrap();
        let mut bytes = vec![0; size as usize];
        client.read_exact(&mut bytes).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn translation_is_bound_to_the_unlocked_session() {
        let app = fixture();
        let request = json!({"version":1,"type":"translate","text":"Hello"});
        assert_eq!(
            exchange(&app, request.clone(), false).await,
            json!({"version":1,"type":"result","text":"你好"})
        );
        assert_eq!(
            exchange(&app, request.clone(), true).await["code"],
            "locked"
        );
        assert_eq!(exchange(&app, request, false).await["code"], "locked");
        assert_eq!(
            exchange(&app, json!({"version":1,"type":"status"}), false).await["state"],
            "locked"
        );
    }

    #[tokio::test]
    async fn invalid_input_cannot_select_an_online_service() {
        let app = fixture();
        for request in [
            json!({"version":1,"type":"translate","text":"bad","provider":"google"}),
            json!({"version":1,"type":"translate","text":"x".repeat(4001)}),
            json!({"version":2,"type":"translate","text":"bad"}),
            json!({"version":1,"type":"translate","text":"\0"}),
        ] {
            assert_eq!(exchange(&app, request, false).await["code"], "invalid");
        }
        let (mut client, mut server) = UnixStream::pair().unwrap();
        client.write_u32_le(LIMIT as u32 + 1).await.unwrap();
        assert!(
            serve(&app, &mut server, |_| async { panic!() })
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn exclusive_private_socket_recovers_after_exit() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("bridge");
        let lock = prepare(&dir).unwrap();
        let listener = UnixListener::bind(dir.join("apple.sock")).unwrap();
        assert!(prepare(&dir).is_err());
        drop(listener);
        drop(lock);
        let _next = prepare(&dir).unwrap();
        assert!(!dir.join("apple.sock").exists());
    }
}
