//! Per-device DM preferences. Neither source text nor translations go to disk.
use crate::{
    chat_commands::NodeState, commands::CommandError, config_store, contact_policy::valid_account,
    device_profile::DeviceProfile, state::AppState,
};
use std::{collections::BTreeSet, sync::Mutex};

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Preferences {
    peers: BTreeSet<String>,
}

fn update(
    settings: &mut Preferences,
    peer: String,
    enabled: Option<bool>,
) -> Result<bool, CommandError> {
    let peers = &mut settings.peers;
    if !valid_account(&peer) || peers.len() > 2048 || !peers.iter().all(|id| valid_account(id)) {
        return Err(CommandError::Validation(
            "Invalid translation preference".into(),
        ));
    }
    match enabled {
        Some(true) if peers.len() == 2048 && !peers.contains(&peer) => Err(
            CommandError::Validation("Translation preference limit".into()),
        ),
        Some(true) => {
            peers.insert(peer);
            Ok(true)
        }
        Some(false) => {
            peers.remove(&peer);
            Ok(false)
        }
        None => Ok(peers.contains(&peer)),
    }
}

#[tauri::command]
pub(crate) async fn conversation_translation(
    auth: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
    owner: String,
    account: String,
    peer: String,
    enabled: Option<bool>,
) -> Result<Option<bool>, CommandError> {
    static WRITER: Mutex<()> = Mutex::new(());
    let profile = DeviceProfile::capture(&auth, &node, &owner, account)?;
    tokio::task::spawn_blocking(move || {
        if !native::available() {
            return Ok(None);
        }
        let path = profile.directory.join("english-translation.json");
        let _writer = WRITER
            .lock()
            .map_err(|_| CommandError::Internal("Translation settings unavailable".into()))?;
        let mut peers = config_store::read_account_bounded(&path, 128 * 1024)?;
        let value = update(&mut peers, peer, enabled)?;
        let prepared = enabled
            .map(|_| config_store::prepare_account_write(&path, &peers))
            .transpose()?;
        profile.with_current(|| {
            if let Some(file) = prepared {
                file.commit_durable()?
            }
            Ok(Some(value))
        })
    })
    .await
    .map_err(|_| CommandError::Internal("Translation settings worker stopped".into()))?
}

#[tauri::command]
pub(crate) async fn translate_message(
    auth: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
    owner: String,
    account: String,
    text: String,
) -> Result<(i32, String), CommandError> {
    let profile = DeviceProfile::capture(&auth, &node, &owner, account)?;
    if text.is_empty() || text.len() > 16000 || text.chars().count() > 4000 || text.contains('\0') {
        return Err(CommandError::Validation("Invalid translation input".into()));
    }
    let result = native::translate(text).await;
    profile.with_current(|| Ok(result))
}

#[cfg(not(target_os = "macos"))]
mod native {
    pub(super) fn available() -> bool {
        false
    }
    pub(super) async fn translate(_: String) -> (i32, String) {
        (3, String::new())
    }
}

#[cfg(target_os = "macos")]
mod native {
    use std::{
        ffi::{CStr, CString, c_char},
        sync::{Mutex, OnceLock},
        time::Duration,
    };
    use tokio::sync::oneshot;
    type Callback = extern "C" fn(u64, *const c_char, i32);
    type Translate = unsafe extern "C" fn(u64, *const c_char, Callback);
    type Reply = oneshot::Sender<(i32, String)>;
    static ACTIVE: Mutex<(u64, Option<Reply>)> = Mutex::new((0, None));

    fn load() -> Option<Translate> {
        static API: OnceLock<Option<Translate>> = OnceLock::new();
        *API.get_or_init(|| {
            if !objc2::available!(macos = 15.0) {
                return None;
            }
            #[cfg(debug_assertions)]
            let path = std::path::PathBuf::from(env!("MESH_TRANSLATION_DEV"));
            #[cfg(not(debug_assertions))]
            let path = std::env::current_exe()
                .ok()?
                .parent()?
                .parent()?
                .join("Frameworks/libMeshTranslation.dylib");
            let path = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
            // SAFETY: fixed application library, retained for the process lifetime.
            // Both C signatures match TranslationBridge.swift.
            unsafe {
                let handle = libc::dlopen(path.as_ptr(), libc::RTLD_LOCAL | libc::RTLD_NOW);
                if handle.is_null() {
                    return None;
                }
                let check = libc::dlsym(handle, c"mesh_translation_available".as_ptr());
                let call = libc::dlsym(handle, c"mesh_translate".as_ptr());
                if check.is_null()
                    || call.is_null()
                    || !std::mem::transmute::<*mut libc::c_void, unsafe extern "C" fn() -> bool>(
                        check,
                    )()
                {
                    return None;
                }
                Some(std::mem::transmute::<*mut libc::c_void, Translate>(call))
            }
        })
    }
    pub(super) fn available() -> bool {
        load().is_some()
    }

    extern "C" fn complete(id: u64, value: *const c_char, status: i32) {
        let Ok(mut slot) = ACTIVE.lock() else { return };
        if slot.0 != id {
            return;
        }
        if let Some(reply) = slot.1.take() {
            // SAFETY: Swift lends this nul-terminated string until callback return.
            let text = if value.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(value) }
                    .to_string_lossy()
                    .into_owned()
            };
            let _ = reply.send((status, text));
        }
    }

    pub(super) async fn translate(text: String) -> (i32, String) {
        let (Some(call), Ok(input)) = (load(), CString::new(text)) else {
            return (3, String::new());
        };
        let (tx, rx) = oneshot::channel();
        // Swift owns the single slot until completion or its deadline, even if
        // the WebView drops its receiver. Never hold a session guard across await.
        let id = {
            let Ok(mut slot) = ACTIVE.lock() else {
                return (3, String::new());
            };
            if slot.1.is_some() {
                return (3, String::new());
            }
            slot.0 = slot.0.wrapping_add(1);
            slot.1 = Some(tx);
            slot.0
        };
        // SAFETY: Swift copies the input before dispatching to the main actor.
        unsafe { call(id, input.as_ptr(), complete) }
        tokio::time::timeout(Duration::from_secs(17), rx)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or((3, String::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(all(target_os = "macos", debug_assertions))]
    #[test]
    fn library_exposes_expected_entry_points() {
        assert_eq!(native::available(), objc2::available!(macos = 15.0));
    }
    #[test]
    fn preferences_reopen_and_isolate_peers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("translation.json");
        let mut peers = Preferences::default();
        assert!(update(&mut peers, "a".repeat(32), Some(true)).unwrap());
        config_store::prepare_account_write(&path, &peers)
            .unwrap()
            .commit_durable()
            .unwrap();
        let mut restored = config_store::read_account_bounded(&path, 128 * 1024).unwrap();
        assert!(update(&mut restored, "a".repeat(32), None).unwrap());
        assert!(!update(&mut restored, "b".repeat(32), None).unwrap());
        assert!(!update(&mut restored, "a".repeat(32), Some(false)).unwrap());
        assert!(update(&mut restored, "../".into(), Some(true)).is_err());
    }
}
