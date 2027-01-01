//! Memory-only, window-bound capabilities for WebView range requests.
use super::{CommandError, ConversationId, EventId, NodeState, parse_channel_id};
use crate::{runtime_admission::RuntimeAdmission, state::AppState};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::{Duration, Instant},
};
use tauri::{
    Manager,
    http::{Request, Response, header},
};
use tokio::sync::{Semaphore, watch};

struct Reader {
    node: Weak<mesh_talk_core::node::Node>,
    _export: Option<Arc<mesh_talk_core::node::VideoExport>>,
    revision: u64,
    window: String,
    file: ConversationId,
    offer: EventId,
    size: u64,
    mime: String,
    expires: Instant,
    speculative: Mutex<Option<u64>>,
    closed: watch::Sender<bool>,
    slots: Semaphore,
}

static READERS: LazyLock<Mutex<HashMap<String, Arc<Reader>>>> = LazyLock::new(Default::default);
static SLOTS: Semaphore = Semaphore::const_new(4);
fn unavailable() -> CommandError {
    CommandError::Authorization("preview unavailable".into())
}

#[tauri::command]
pub async fn early_thumbnail<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: tauri::State<'_, NodeState>,
    file_conv: String,
) -> Result<tauri::ipc::Response, CommandError> {
    let session = app.state::<AppState>();
    let admission = RuntimeAdmission::capture_current(session.inner(), &state)?;
    let revision = session.app_lock().authorization_revision()?;
    let mut lock = session.app_lock().subscribe_authorization()?;
    let mut owner = session.session().subscribe_changes();
    let file = parse_channel_id(&file_conv)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let _slot = SLOTS.try_acquire().map_err(|_| unavailable())?;
                admission.checked_at_lock_revision(runtime, revision, || Ok(()))?;
                let node = runtime.handle();
                let bytes = tokio::select! {
                    _ = lock.changed() => return Err(unavailable()),
                    _ = owner.changed() => return Err(unavailable()),
                    result = tokio::time::timeout(Duration::from_secs(5), node.early_thumbnail(file)) =>
                        result.map_err(|_| unavailable())??,
                };
                admission.checked_at_lock_revision(runtime, revision, || {
                    Ok(tauri::ipc::Response::new(bytes))
                })
            })
        })
        .await
}

#[tauri::command]
pub async fn open_video_reader<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    state: tauri::State<'_, NodeState>,
    file_conv: String,
) -> Result<String, CommandError> {
    let session = webview.state::<AppState>();
    let admission = RuntimeAdmission::capture_current(session.inner(), &state)?;
    let revision = session.app_lock().authorization_revision()?;
    let window = webview.label().to_owned();
    let file = parse_channel_id(&file_conv)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                admission.checked_at_lock_revision(runtime, revision, || Ok(()))?;
                let node = runtime.handle();
                let weak = Arc::downgrade(&node);
                let (offer, size, mime) =
                    tokio::task::spawn_blocking(move || node.video_offer(file))
                        .await
                        .map_err(|_| unavailable())??;
                let export = runtime.handle().watch_video_export(file);
                admission.checked_at_lock_revision(runtime, revision, || {
                    let mut readers = READERS.lock().expect("readers");
                    readers.retain(|_, r| {
                        r.expires > Instant::now() && r.revision == revision && r.node.ptr_eq(&weak)
                    });
                    if readers.len() >= 16 {
                        return Err(unavailable());
                    }
                    let token = hex::encode(rand::random::<[u8; 32]>());
                    readers.insert(
                        token.clone(),
                        Arc::new(Reader {
                            node: weak,
                            _export: export,
                            revision,
                            window,
                            file,
                            offer,
                            size,
                            mime,
                            closed: watch::channel(false).0,
                            slots: Semaphore::new(2),
                            speculative: Mutex::new(Some(2 * 1024 * 1024)),
                            expires: Instant::now() + Duration::from_secs(4 * 3600),
                        }),
                    );
                    Ok(token)
                })
            })
        })
        .await
}

#[tauri::command]
pub fn activate_video_reader<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    token: String,
) -> Result<(), CommandError> {
    let readers = READERS.lock().expect("readers");
    let r = readers
        .get(&token)
        .filter(|r| r.window == webview.label() && r.expires > Instant::now())
        .ok_or_else(unavailable)?;
    *r.speculative.lock().expect("preview budget") = None;
    Ok(())
}

#[tauri::command]
pub fn close_video_reader(token: String) {
    if let Some(reader) = READERS.lock().expect("readers").remove(&token) {
        reader.closed.send_replace(true);
    }
}

fn interval(value: &str, size: u64) -> Option<(u64, u64)> {
    let (first, last) = value.strip_prefix("bytes=")?.split_once('-')?;
    let (start, end) = match (first, last) {
        ("", suffix) => (size.saturating_sub(suffix.parse::<u64>().ok()?), size),
        (start, "") => (start.parse().ok()?, size),
        (start, end) => (
            start.parse().ok()?,
            size.min(end.parse::<u64>().ok()?.saturating_add(1)),
        ),
    };
    if start >= end {
        return None;
    }
    Some((start, (end - start).min(256 * 1024)))
}

// Do not hold an initial metadata probe behind up to four sequential remote
// chunk exchanges. Preserve small probes, tail reads and active playback.
fn admitted_length(start: u64, len: u64, budget: Option<&mut u64>) -> Option<u64> {
    let Some(remaining) = budget else {
        return Some(len);
    };
    let first = mesh_talk_core::file::CHUNK_SIZE as u64;
    let take = if start < first {
        len.min(first - start)
    } else {
        len
    };
    *remaining = remaining.checked_sub(take)?;
    Some(take)
}

async fn serve(
    admission: RuntimeAdmission,
    app: &AppState,
    token: String,
    window: String,
    request: Request<Vec<u8>>,
) -> Result<Response<Vec<u8>>, CommandError> {
    let reader = READERS
        .lock()
        .expect("readers")
        .get(&token)
        .cloned()
        .ok_or_else(unavailable)?;
    let mut closed = reader.closed.subscribe();
    let mut lock = app.app_lock().subscribe_authorization()?;
    let mut owner = app.session().subscribe_changes();
    let check = move || {
        if reader.window != window
            || reader.expires <= Instant::now()
            || !READERS
                .lock()
                .expect("readers")
                .get(&token)
                .is_some_and(|r| Arc::ptr_eq(r, &reader))
        {
            return Err(unavailable());
        }
        Ok(reader.clone())
    };
    let head = request.method() == "HEAD";
    if !head && request.method() != "GET" {
        return Err(unavailable());
    }
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                let r = check()?;
                let _slot = r.slots.try_acquire().map_err(|_| unavailable())?;
                let node = runtime.handle();
                if !r.node.ptr_eq(&Arc::downgrade(&node)) {
                    return Err(unavailable());
                }
                admission.checked_at_lock_revision(runtime, r.revision, || Ok(()))?;
                let response = Response::builder()
                    .header(header::CACHE_CONTROL, "no-store")
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header("X-Content-Type-Options", "nosniff")
                    .header("Content-Security-Policy", "default-src 'none'")
                    .header(header::CONTENT_TYPE, &r.mime);
                let range = request
                    .headers()
                    .get(header::RANGE)
                    .map_or(Some("bytes=0-"), |v| v.to_str().ok());
                let Some((start, len)) = range.and_then(|v| interval(v, r.size)) else {
                    return Ok(response
                        .status(416)
                        .header(header::CONTENT_RANGE, format!("bytes */{}", r.size))
                        .body(Vec::new())
                        .unwrap());
                };
                let (response, bytes) = if head {
                    if node.video_offer(r.file)?.0 != r.offer {
                        return Err(unavailable());
                    }
                    (response.header(header::CONTENT_LENGTH, r.size), vec![])
                } else {
                    let len = admitted_length(
                        start,
                        len,
                        r.speculative.lock().expect("preview budget").as_mut(),
                    )
                    .ok_or_else(unavailable)?;
                    let bytes = tokio::select! {
                        biased;
                        _ = closed.changed() => return Err(unavailable()),
                        _ = lock.changed() => return Err(unavailable()),
                        _ = owner.changed() => return Err(unavailable()),
                        result = tokio::time::timeout(
                            Duration::from_secs(10),
                            node.video_range(r.file, r.offer, start, len),
                        ) => result.map_err(|_| unavailable())??,
                    };
                    (
                        response
                            .status(206)
                            .header(header::CONTENT_LENGTH, len)
                            .header(
                                header::CONTENT_RANGE,
                                format!("bytes {start}-{}/{}", start + len - 1, r.size),
                            ),
                        bytes,
                    )
                };
                admission.checked_at_lock_revision(runtime, r.revision, || {
                    check()?;
                    response.body(bytes).map_err(|_| unavailable())
                })
            })
        })
        .await
}

// WebKitGTK's media backend cannot load a custom URI. Feed MediaSource
// through the very same window, authorization, range and budget checks.
#[tauri::command]
pub async fn read_video_range<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    token: String,
    start: u64,
    length: u64,
) -> Result<tauri::ipc::Response, CommandError> {
    let end = start
        .checked_add(length.checked_sub(1).ok_or_else(unavailable)?)
        .ok_or_else(unavailable)?;
    let request = Request::builder()
        .header(header::RANGE, format!("bytes={start}-{end}"))
        .body(Vec::new())
        .map_err(|_| unavailable())?;
    let _permit = SLOTS.try_acquire().map_err(|_| unavailable())?;
    let app = webview.state::<AppState>();
    let admission = RuntimeAdmission::capture_current(&app, &webview.state::<NodeState>())?;
    let response = serve(admission, &app, token, webview.label().to_owned(), request).await?;
    if response.status() != 206 {
        return Err(unavailable());
    }
    Ok(tauri::ipc::Response::new(response.into_body()))
}

pub(crate) fn video_protocol<R: tauri::Runtime>(
    ctx: tauri::UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let app = ctx.app_handle().clone();
    let window = ctx.webview_label().to_owned();
    let token = request.uri().path().trim_start_matches('/').to_owned();
    tauri::async_runtime::spawn(async move {
        let result = async {
            let _permit = SLOTS.try_acquire().map_err(|_| unavailable())?;
            let admission = RuntimeAdmission::capture_current(
                &app.state::<AppState>(),
                &app.state::<NodeState>(),
            )?;
            serve(admission, &app.state::<AppState>(), token, window, request).await
        }
        .await;
        responder.respond(result.unwrap_or_else(|_| {
            Response::builder()
                .status(403)
                .header(header::CACHE_CONTROL, "no-store")
                .body(Vec::new())
                .unwrap()
        }));
    });
}

#[cfg(test)]
pub(crate) async fn test_video_response(
    app: &AppState,
    node: &NodeState,
    token: &str,
    window: &str,
    request: Request<Vec<u8>>,
) -> Result<Response<Vec<u8>>, CommandError> {
    let admission = RuntimeAdmission::capture_current(app, node)?;
    serve(admission, app, token.into(), window.into(), request).await
}

#[cfg(test)]
mod tests {
    use super::{admitted_length, interval};

    #[test]
    fn startup_reads_do_not_wait_for_unrelated_chunks_or_increase_the_budget() {
        let first = mesh_talk_core::file::CHUNK_SIZE as u64;
        let mut remaining = first * 2;
        assert_eq!(admitted_length(0, 2, Some(&mut remaining)), Some(2));
        assert_eq!(
            admitted_length(2, first * 4, Some(&mut remaining)),
            Some(first - 2)
        );
        assert_eq!(remaining, first);
        assert_eq!(
            admitted_length(first * 9, 17, Some(&mut remaining)),
            Some(17)
        );
        assert_eq!(admitted_length(first, first, Some(&mut remaining)), None);
        assert_eq!(remaining, first - 17);
        assert_eq!(admitted_length(0, first * 4, None), Some(first * 4));
    }

    #[test]
    fn video_intervals_bound_seek_tail_and_reject_invalid_ranges() {
        assert_eq!(interval("bytes=0-", 1 << 33), Some((0, 256 * 1024)));
        assert_eq!(interval("bytes=-15", 100), Some((85, 15)));
        assert_eq!(interval("bytes=39-39", 100), Some((39, 1)));
        assert_eq!(interval("bytes=90-200", 100), Some((90, 10)));
        for bad in [
            "bytes=100-",
            "bytes=4-3",
            "bytes=-0",
            "bytes=0-1,4-6",
            "other=1-",
        ] {
            assert_eq!(interval(bad, 100), None);
        }
    }
}
