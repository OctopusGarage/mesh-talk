//! One short-lived local speech session. Only mono 16 kHz samples cross the bridge.
use crate::{
    chat_commands::NodeState, commands::CommandError, device_profile::DeviceProfile,
    state::AppState,
};

use std::{sync::Mutex, time::Duration};
use tokio::sync::{Semaphore, oneshot};

// Only one microphone and one permission prompt. Dropping the sender retires
// the old observer. No session guard is held while Swift or the OS is running.
static START: Semaphore = Semaphore::const_new(1);
static ACTIVE: Mutex<Option<(String, oneshot::Sender<()>)>> = Mutex::new(None);

fn release(key: &str) {
    if let Ok(mut active) = ACTIVE.lock()
        && active.as_ref().is_some_and(|(id, _)| id == key)
    {
        active.take();
    }
}

fn valid_locale(locale: &str) -> bool {
    // Bound the IPC token. The native recognizer checks exact locale support.
    let mut parts = locale.split('-');
    let language = parts.next().unwrap_or_default();
    locale.len() <= 64
        && (2..=8).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_alphabetic())
        && parts.all(|part| {
            (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

#[derive(serde::Serialize)]
pub(crate) struct SpeechReadiness {
    permission: String,
    languages: std::collections::HashMap<String, String>,
}

#[tauri::command]
pub(crate) async fn speech_readiness(
    locales: Vec<String>,
) -> Result<SpeechReadiness, CommandError> {
    // The ten menu entries plus the current system locale.
    if locales.len() > 11 || !locales.iter().any(|s| valid_locale(s)) {
        return Err(CommandError::InvalidInput("invalid speech locales".into()));
    }
    tokio::task::spawn_blocking(move || SpeechReadiness {
        permission: native("", "permissions", &[]),
        languages: locales
            .into_iter()
            // A malformed extra system locale cannot suppress the other menu items.
            .filter(|locale| valid_locale(locale))
            .map(|locale| {
                let status = native("", &format!("check:{locale}"), &[]);
                (locale, status)
            })
            .collect(),
    })
    .await
    .map_err(|_| CommandError::Internal("speech unavailable".into()))
}

fn settings_url(target: &str) -> Option<&'static str> {
    match target {
        "microphone" => {
            Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
        }
        "speech" => Some(
            "x-apple.systempreferences:com.apple.preference.security?Privacy_SpeechRecognition",
        ),
        "keyboard" => Some("x-apple.systempreferences:com.apple.Keyboard-Settings.extension"),
        _ => None,
    }
}

#[tauri::command]
pub(crate) async fn open_speech_settings<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    target: String,
) -> Result<(), CommandError> {
    use tauri_plugin_opener::OpenerExt;
    crate::app_lock::reject_if_locked(&app)?;
    let url = settings_url(&target)
        .filter(|_| cfg!(target_os = "macos"))
        .ok_or_else(|| CommandError::InvalidInput("invalid speech settings".into()))?;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|_| CommandError::Internal("cannot open speech settings".into()))?;
    #[cfg(target_os = "macos")]
    crate::permissions::guide_settings(match target.as_str() {
        "speech" => 6,
        "microphone" => 4,
        _ => 0,
    });
    Ok(())
}

fn valid(id: &str, action: &str, count: usize) -> bool {
    id.len() == 36
        && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        && match action {
            "append" => (1..=8192).contains(&count),
            "finish" | "cancel" => count == 0,
            other => count == 0 && other.strip_prefix("start:").is_some_and(valid_locale),
        }
}

#[tauri::command]
pub(crate) async fn voice_input(
    auth: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
    owner: String,
    account: String,
    id: String,
    action: String,
    pcm: Vec<i16>,
) -> Result<String, CommandError> {
    if !valid(&id, &action, pcm.len()) {
        return Err(CommandError::InvalidInput("invalid speech input".into()));
    }
    let start = action.starts_with("start:");
    let ending = matches!(action.as_str(), "finish" | "cancel");
    let observers = if start {
        Some((
            auth.app_lock().subscribe_authorization()?,
            auth.session().subscribe_changes(),
        ))
    } else {
        None
    };
    let revision = auth.app_lock().authorization_revision()?;
    let key = format!("{owner}:{account}:{revision}:{id}");
    let profile = DeviceProfile::capture(&auth, &node, &owner, account)?;
    tokio::task::spawn_blocking(move || {
        let _permit = if start {
            let Ok(permit) = START.try_acquire() else {
                return Ok("!failed".to_owned());
            };
            Some(permit)
        } else {
            None
        };
        profile.with_current(|| Ok(()))?;
        let result = native(&key, &action, &pcm);
        if ending {
            release(&key);
        }
        if let Some((mut lock, mut session)) = observers
            && result.is_empty()
        {
            let (tx, rx) = oneshot::channel();
            let watched = key.clone();
            if let Err(error) = profile.with_current(|| {
                *ACTIVE
                    .lock()
                    .map_err(|_| CommandError::Internal("speech unavailable".into()))? =
                    Some((key.clone(), tx));
                Ok(())
            }) {
                native(&key, "cancel", &[]);
                return Err(error);
            }
            tokio::spawn(async move {
                tokio::select! {
                    _ = rx => return,
                    _ = lock.changed() => (),
                    _ = session.changed() => (),
                    _ = tokio::time::sleep(Duration::from_secs(75)) => (),
                }
                release(&watched);
                let _ = tokio::task::spawn_blocking(move || native(&watched, "cancel", &[])).await;
            });
        }
        profile.with_current(|| Ok(result))
    })
    .await
    .map_err(|_| CommandError::Internal("speech unavailable".into()))?
}

#[cfg(not(target_os = "macos"))]
fn native(_: &str, _: &str, _: &[i16]) -> String {
    "!unsupported".into()
}

#[cfg(target_os = "macos")]
fn native(key: &str, action: &str, pcm: &[i16]) -> String {
    use std::ffi::{CStr, CString, c_char};
    unsafe extern "C" {
        fn mesh_speech(
            id: *const c_char,
            op: *const c_char,
            samples: *const i16,
            count: usize,
        ) -> *mut c_char;
    }
    let Ok(key) = CString::new(key) else {
        return "!failed".into();
    };
    let op = CString::new(action).expect("validated ASCII action");
    // SAFETY: Swift copies input before returning, and transfers a strdup allocation.
    unsafe {
        let ptr = mesh_speech(key.as_ptr(), op.as_ptr(), pcm.as_ptr(), pcm.len());
        if ptr.is_null() {
            return "!failed".into();
        }
        let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
        libc::free(ptr.cast());
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn detached_audio_is_rejected_without_opening_a_recognizer() {
        for action in ["append", "finish", "cancel"] {
            assert_eq!(native("absent", action, &[0]), "!failed");
        }
    }

    #[test]
    fn settings_allow_only_known_panes() {
        assert!(
            settings_url("microphone")
                .unwrap()
                .ends_with("Privacy_Microphone")
        );
        assert!(
            settings_url("speech")
                .unwrap()
                .ends_with("Privacy_SpeechRecognition")
        );
        assert!(
            settings_url("keyboard")
                .unwrap()
                .contains("Keyboard-Settings")
        );
        assert!(settings_url("https://example.org").is_none());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn probe_real_recognizers_without_prompting_or_opening_audio() {
        assert!(speech_readiness(vec!["en-US".into(); 12]).await.is_err());
        assert!(speech_readiness(vec!["../".into()]).await.is_err());
        let report = speech_readiness(vec![
            "zh-CN".into(),
            "en-US".into(),
            "es-419".into(),
            "../".into(),
        ])
        .await
        .unwrap();
        assert!(matches!(
            report.permission.as_str(),
            "" | "speech" | "microphone" | "both"
        ));
        assert_eq!(report.languages.len(), 3);
        assert!(report.languages.contains_key("es-419"));
        assert!(report.languages.contains_key("en-US"));
        assert!(!report.languages.contains_key("../"));
        for state in report.languages.values() {
            assert!(matches!(
                state.as_str(),
                "ready" | "!busy" | "!setup" | "!unsupported"
            ));
        }
    }

    #[test]
    fn bound_audio_and_reject_unknown_operations() {
        let id = "30ac3e41-91d2-46ba-bc3e-f0ffe877b0ea";
        assert!(valid(id, "start:zh-CN", 0));
        assert!(valid(id, "start:es-419", 0));
        assert!(!valid(id, "start:es--419", 0));
        assert!(!valid(id, "start:419", 0));
        assert!(valid(id, "append", 8192));
        assert!(!valid(id, "append", 8193));
        assert!(!valid(id, "append", 0));
        assert!(!valid(id, "start:../", 0));
        assert!(!valid(id, "finish", 3));
        assert!(!valid(id, "upload", 0));
        assert!(!valid("", "cancel", 0));
    }
}
