fn trusted_document(uri: Option<&str>) -> bool {
    uri.is_some_and(|uri| {
        let matches = |origin: &str| {
            uri.strip_prefix(origin)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with(['/', '?', '#']))
        };
        matches("tauri://localhost") || (cfg!(dev) && matches("http://localhost:5173"))
    })
}

fn question(audio: bool, video: bool, display: bool) -> Option<&'static str> {
    match (audio, video, display) {
        // WebKitGTK asks separately for display devices. The system portal
        // still owns source selection. Never approve a mixed media request.
        (false, false, true) => Some("Allow Mesh Talk to share the screen or window you select?"),
        (true, true, false) => Some("Allow Mesh Talk to use your microphone and camera?"),
        (true, false, false) => Some("Allow Mesh Talk to use your microphone?"),
        (false, true, false) => Some("Allow Mesh Talk to use your camera?"),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn install(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    use gtk::{glib::translate::ToGlibPtr, prelude::*};
    use std::{cell::RefCell, rc::Rc};
    use tauri::Manager;
    use webkit2gtk::{
        PermissionRequestExt, SettingsExt, UserMediaPermissionRequestExt, WebViewExt,
    };

    let handle = window.app_handle().clone();
    window.with_webview(move |platform| {
        let view = platform.inner();
        if let Some(settings) = WebViewExt::settings(&view) {
            settings.set_enable_media_stream(true);
            settings.set_enable_webrtc(true);
        }
        let pending = Rc::new(RefCell::new(None::<gtk::MessageDialog>));
        let pending_navigation = pending.clone();
        view.connect_load_changed(move |_, event| {
            if event == webkit2gtk::LoadEvent::Started {
                let dialog = pending_navigation.borrow_mut().take();
                if let Some(dialog) = dialog {
                    dialog.response(gtk::ResponseType::Cancel);
                }
            }
        });
        view.connect_permission_request(move |view, request| {
            let Some(media) = request.downcast_ref::<webkit2gtk::UserMediaPermissionRequest>()
            else {
                return false;
            };
            // The GTK bindings expose the camera/mic properties, but display sharing
            // (including display audio) has its own WebKit 2.34+ API.
            let display = unsafe {
                webkit2gtk::ffi::webkit_user_media_permission_is_for_display_device(
                    media.to_glib_none().0,
                ) != 0
            };
            let text = question(
                media.is_for_audio_device(),
                media.is_for_video_device(),
                display,
            );
            let parent = view
                .toplevel()
                .and_then(|w| w.downcast::<gtk::Window>().ok());
            let app = handle.state::<crate::state::AppState>();
            let lease = app.session().capture();
            let revision = app.app_lock().authorization_revision();
            let (Some(text), Some(parent), Ok(lease), Ok(revision)) =
                (text, parent, lease, revision)
            else {
                request.deny();
                return true;
            };
            if pending.borrow().is_some()
                || !trusted_document(view.uri().as_deref())
                || crate::app_lock::app_locked(&handle)
            {
                request.deny();
                return true;
            }
            let dialog = gtk::MessageDialog::new(
                Some(&parent),
                gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
                gtk::MessageType::Question,
                gtk::ButtonsType::YesNo,
                text,
            );
            dialog.set_default_response(gtk::ResponseType::No);
            let app = (*app).clone();
            let request = request.clone();
            let view = view.downgrade();
            let pending_response = Rc::downgrade(&pending);
            dialog.connect_response(move |dialog, response| {
                if let Some(pending) = pending_response.upgrade() {
                    pending.borrow_mut().take();
                }
                if response == gtk::ResponseType::Yes
                    && app
                        .session()
                        .matching(&lease, |_| {
                            app.app_lock()
                                .with_unchanged_revision(revision, || Ok(()))
                                .is_ok()
                        })
                        .unwrap_or(false)
                    && view
                        .upgrade()
                        .is_some_and(|v| trusted_document(v.uri().as_deref()))
                {
                    request.allow();
                } else {
                    request.deny();
                }
                // This is the final use of this single-request dialog. Destroying it
                // avoids a second response from another window-close event.
                unsafe { dialog.destroy() };
            });
            pending.replace(Some(dialog.clone()));
            dialog.show_all();
            true
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_packaged_application_can_request_capture() {
        assert!(trusted_document(Some("tauri://localhost")));
        assert!(trusted_document(Some("tauri://localhost/index.html")));
        for uri in [
            None,
            Some("https://localhost/"),
            Some("tauri://localhost.example/"),
            Some("tauri://localhost@elsewhere/"),
            Some("tauri://localhost:9000/"),
        ] {
            assert!(!trusted_document(uri));
        }
    }

    #[test]
    fn names_every_requested_device_and_isolates_display_capture() {
        assert!(question(false, false, false).is_none());
        assert!(
            question(false, false, true)
                .unwrap()
                .contains("screen or window")
        );
        assert!(question(false, true, true).is_none());
        assert!(question(true, false, true).is_none());
        assert!(question(true, true, true).is_none());
        assert!(question(true, false, false).unwrap().contains("microphone"));
        assert!(question(false, true, false).unwrap().contains("camera"));
        let both = question(true, true, false).unwrap();
        assert!(both.contains("camera") && both.contains("microphone"));
    }
}
