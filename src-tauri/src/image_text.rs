//! Preview-scoped, bounded system OCR for ordinary image previews.
use crate::{
    chat_commands::NodeState, commands::CommandError, runtime_admission::RuntimeAdmission,
    state::AppState,
};
use base64::Engine;

const MAX_PNG_BYTES: usize = 8 * 1024 * 1024;

fn decode_png(encoded: &str) -> Result<Vec<u8>, CommandError> {
    if encoded.len() > MAX_PNG_BYTES * 4 / 3 + 4 {
        return Err(CommandError::InvalidInput(
            "image text input exceeds limit".into(),
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| CommandError::InvalidInput("invalid image encoding".into()))?;
    if bytes.len() > MAX_PNG_BYTES
        || bytes.len() < 33
        || &bytes[..8] != b"\x89PNG\r\n\x1a\n"
        || &bytes[12..16] != b"IHDR"
    {
        return Err(CommandError::InvalidInput(
            "expected bounded PNG image".into(),
        ));
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 4_000_000 {
        return Err(CommandError::InvalidInput(
            "image text dimensions exceed limit".into(),
        ));
    }
    Ok(bytes)
}

#[derive(serde::Serialize)]
pub struct TextRegion {
    text: String,
    // Normalized image coordinates, with a top-left origin like the WebView.
    bounds: [f64; 4],
}

#[derive(serde::Serialize)]
#[serde(untagged)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Recognition {
    Plain(String),
    Regions(Vec<TextRegion>),
}

#[cfg(any(test, target_os = "macos"))]
fn image_bounds([x, y, w, h]: [f64; 4]) -> Option<[f64; 4]> {
    if ![x, y, w, h].into_iter().all(f64::is_finite) {
        return None;
    }
    let left = x.max(0.);
    let top = (1. - y - h).max(0.);
    let width = (x + w).min(1.) - left;
    let height = (1. - y).min(1.) - top;
    (width > 0. && height > 0.).then_some([left, top, width, height])
}

#[cfg(any(test, target_os = "macos"))]
fn check_result_count(count: usize) -> Result<(), CommandError> {
    if count > 4096 {
        return Err(CommandError::InvalidInput(
            "recognized text exceeds limit".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_partial_transcripts() {
        assert!(super::check_result_count(4096).is_ok());
        assert!(super::check_result_count(4097).is_err());
    }

    use super::*;
    #[test]
    fn image_text_converts_bottom_left_and_clips_to_pixels() {
        assert_eq!(
            image_bounds([-0.25, 0.5, 0.5, 0.25]),
            Some([0., 0.25, 0.25, 0.25])
        );
        assert!(image_bounds([1.1, 0., 0.5, 0.5]).is_none());
        assert!(image_bounds([0., f64::NAN, 0.5, 0.5]).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a PNG and a known phrase in the source image"]
    fn image_text_native_regions() {
        let bytes = std::fs::read(std::env::var("MESH_TALK_OCR_TEST_PNG").unwrap()).unwrap();
        let phrase = std::env::var("MESH_TALK_OCR_TEST_PHRASE").unwrap();
        let Recognition::Regions(regions) = recognize(&bytes, true).unwrap() else {
            unreachable!()
        };
        assert!(regions.iter().any(|r| r.text.contains(&phrase)));
        assert!(regions.iter().all(|r| {
            let [x, y, w, h] = r.bounds;
            x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= 1. && y + h <= 1.
        }));
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires an explicitly supplied multilingual PNG fixture"]
    fn image_text_native_multilingual_png() {
        let path = std::env::var("MESH_TALK_OCR_TEST_PNG").expect("set MESH_TALK_OCR_TEST_PNG");
        let bytes = std::fs::read(path).unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        let bytes = decode_png(&encoded).unwrap();
        let Recognition::Plain(text) = recognize(&bytes, false).unwrap() else {
            unreachable!()
        };
        assert!(text.contains("Mesh Talk native OCR 12345"), "{text}");
        assert!(text.contains("图片文字识别测试"), "{text}");
    }
    #[test]
    fn image_text_rejects_unbounded_or_invalid_inputs() {
        assert!(decode_png("not base64").is_err());
        assert!(decode_png(&"a".repeat(MAX_PNG_BYTES * 4 / 3 + 5)).is_err());
        let mut bytes = vec![0; 33];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes[12..16].copy_from_slice(b"IHDR");
        bytes[16..20].copy_from_slice(&4000_u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&4000_u32.to_be_bytes());
        assert!(decode_png(&base64::engine::general_purpose::STANDARD.encode(&bytes)).is_err());
    }
}

#[tauri::command]
pub async fn owner_recognize_image_text(
    owner: String,
    png: String,
    layout: Option<bool>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Recognition, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let revision = app.app_lock().authorization_revision()?;
    let layout = layout.unwrap_or(false);
    static CAPACITY: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(1)));
    let permit = CAPACITY
        .clone()
        .try_acquire_owned()
        .map_err(|_| CommandError::InvalidInput("image recognition is busy; try again".into()))?;
    admission.with_runtime(|_| Ok(())).await?;
    let worker_app = (*app).clone();
    let lease = admission.lease().clone();
    let task = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        // Check authority after blocking-pool admission; no session guard spans OCR.
        worker_app
            .session()
            .matching(&lease, |_| {
                worker_app
                    .app_lock()
                    .with_unchanged_revision(revision, || Ok(()))
            })
            .map_err(CommandError::Authorization)??;
        let bytes = decode_png(&png)?;
        recognize(&bytes, layout)
    });
    let text = tokio::time::timeout(std::time::Duration::from_secs(20), task)
        .await
        .map_err(|_| CommandError::InvalidInput("image recognition timed out".into()))?
        .map_err(|_| CommandError::InvalidInput("image recognition failed".into()))??;
    admission
        .with_runtime(|_| {
            app.app_lock()
                .with_unchanged_revision(revision, || Ok(text))
        })
        .await
}

#[cfg(not(target_os = "macos"))]
fn recognize(_bytes: &[u8], _layout: bool) -> Result<Recognition, CommandError> {
    Err(CommandError::InvalidInput(
        "system image text is unavailable on this platform".into(),
    ))
}

#[cfg(target_os = "macos")]
fn recognize(bytes: &[u8], layout: bool) -> Result<Recognition, CommandError> {
    use objc2::{
        class, msg_send,
        rc::{Allocated, Retained, autoreleasepool},
        runtime::AnyObject,
    };
    use objc2_foundation::NSString;
    #[link(name = "Vision", kind = "framework")]
    unsafe extern "C" {}
    // SAFETY: Foundation/Vision objects stay on this worker, NSData copies bounded input,
    // selectors match Apple's Objective-C APIs, and retained values outlive every call.
    unsafe {
        autoreleasepool(|_| {
            let data: Retained<AnyObject> =
                msg_send![class!(NSData), dataWithBytes: bytes.as_ptr(), length: bytes.len()];
            let request_class = objc2::runtime::AnyClass::get(c"VNRecognizeTextRequest")
                .ok_or_else(|| {
                    CommandError::InvalidInput(
                        "system image text requires macOS 10.15 or later".into(),
                    )
                })?;
            let request: Retained<AnyObject> = msg_send![request_class, new];
            let _: () = msg_send![&request, setRecognitionLevel: 0_isize];
            let zh = NSString::from_str("zh-Hans");
            let en = NSString::from_str("en-US");
            let languages = [
                Retained::as_ptr(&zh).cast::<AnyObject>(),
                Retained::as_ptr(&en).cast::<AnyObject>(),
            ];
            let languages: Retained<AnyObject> = msg_send![class!(NSArray), arrayWithObjects: languages.as_ptr(), count: languages.len()];
            let _: () = msg_send![&request, setRecognitionLanguages: &*languages];
            let options: Retained<AnyObject> = msg_send![class!(NSDictionary), new];
            let handler: Allocated<AnyObject> = msg_send![class!(VNImageRequestHandler), alloc];
            let handler: Retained<AnyObject> =
                msg_send![handler, initWithData: &*data, options: &*options];
            let requests = [Retained::as_ptr(&request)];
            let requests: Retained<AnyObject> =
                msg_send![class!(NSArray), arrayWithObjects: requests.as_ptr(), count: 1_usize];
            let mut error: *mut AnyObject = std::ptr::null_mut();
            let ok: bool = msg_send![&handler, performRequests: &*requests, error: &mut error];
            if !ok {
                return Err(CommandError::InvalidInput(
                    "system image recognition failed".into(),
                ));
            }
            let results: Retained<AnyObject> = msg_send![&request, results];
            let count: usize = msg_send![&results, count];
            let mut lines = Vec::new();
            let mut regions = Vec::new();
            let mut total = 0;
            check_result_count(count)?;
            for index in 0..count {
                let observation: Retained<AnyObject> = msg_send![&results, objectAtIndex: index];
                let candidates: Retained<AnyObject> =
                    msg_send![&observation, topCandidates: 1_usize];
                let n: usize = msg_send![&candidates, count];
                if n == 0 {
                    continue;
                }
                let candidate: Retained<AnyObject> = msg_send![&candidates, objectAtIndex: 0_usize];
                let text: Retained<NSString> = msg_send![&candidate, string];
                let text = text.to_string();
                total += text.len();
                if total > 256 * 1024 {
                    return Err(CommandError::InvalidInput(
                        "recognized text exceeds limit".into(),
                    ));
                }
                if layout {
                    let rect: objc2_foundation::NSRect = msg_send![&observation, boundingBox];
                    if let Some(bounds) = image_bounds([
                        rect.origin.x,
                        rect.origin.y,
                        rect.size.width,
                        rect.size.height,
                    ]) {
                        regions.push(TextRegion { text, bounds });
                    }
                } else {
                    lines.push(text);
                }
            }
            if layout {
                Ok(Recognition::Regions(regions))
            } else {
                Ok(Recognition::Plain(lines.join("\n")))
            }
        })
    }
}
