//! Hosted macOS fixture. Exercise the shipping IPC and AppKit paths in an isolated bundle.
#[cfg(target_os = "macos")]
fn main() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::path::PathBuf;
    use tauri::{Listener, webview::PageLoadEvent};

    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted")
    );
    let root = PathBuf::from(std::env::args_os().nth(1).expect("fixture data root"));
    let phase = std::env::args().nth(2).expect("icon phase");
    assert!(matches!(phase.as_str(), "select" | "restart"));
    mesh_talk::run_tauri_configured(Some(root), None, |builder| {
        builder.plugin(
            tauri::plugin::Builder::<tauri::Wry, ()>::new("native-icon-eval")
                .setup(|app, _| {
                    let handle = app.clone();
                    app.once("icon-eval-result", move |event| {
                        eprintln!("icon-eval-result {}", event.payload());
                        handle.exit(i32::from(event.payload() != "\"passed\""));
                    });
                    Ok(())
                })
                .on_page_load(move |webview, load| {
                    if webview.label() == "main" && matches!(load.event(), PageLoadEvent::Finished)
                    {
                        let script = include_str!("native-icon-eval.js")
                            .replace(
                                "CUSTOM_PNG_LITERAL",
                                &serde_json::to_string(&STANDARD.encode(include_bytes!(
                                    "../../frontend/src/assets/default-icons/aurora.png"
                                )))
                                .unwrap(),
                            )
                            .replace("PHASE_LITERAL", &serde_json::to_string(&phase).unwrap());
                        webview.eval(script).expect("start native icon checks");
                    }
                })
                .build(),
        )
    });
}

#[cfg(not(target_os = "macos"))]
fn main() {}
