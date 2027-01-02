//! Commands for the active Nearby Posts board. A view lifetime owns its network requests.
use super::NodeState;
use crate::{
    commands::CommandError,
    runtime_admission::RuntimeAdmission,
    state::{AppState, SessionLease},
};
use mesh_talk_core::node::{
    ForumSharingScope, NearbyConflict, NearbyEntry, NearbyFavorite, NearbyPost,
};
use serde::Serialize;
use tokio::sync::watch;

mod discussion;
pub use discussion::*;
mod dropped_image;
pub use dropped_image::*;
#[derive(Clone, Default)]
pub(crate) struct NearbyView(
    watch::Sender<Option<(SessionLease, String)>>,
    dropped_image::DroppedImages,
    // One pending activation shared by Forum and Moments. Never held across await.
    std::sync::Arc<std::sync::Mutex<Option<(SessionLease, String)>>>,
);

impl NearbyView {
    fn reserve(&self, lease: &SessionLease, view: &str) -> Result<(), CommandError> {
        if view.is_empty() || view.len() > 128 {
            return Err(CommandError::InvalidInput("invalid forum view".into()));
        }
        *self.2.lock().unwrap_or_else(|e| e.into_inner()) = Some((lease.clone(), view.to_owned()));
        Ok(())
    }

    fn subscribe(
        &self,
        lease: &SessionLease,
        view: &str,
        open: bool,
    ) -> Result<watch::Receiver<Option<(SessionLease, String)>>, CommandError> {
        if view.is_empty() || view.len() > 128 {
            return Err(CommandError::InvalidInput("invalid forum view".into()));
        }
        let key = Some((lease.clone(), view.to_owned()));
        if open {
            let mut pending = self.2.lock().unwrap_or_else(|e| e.into_inner());
            if *pending != key {
                return Err(closed());
            }
            *pending = None;
            self.0.send_if_modified(|current| {
                if current == &key {
                    return false;
                }
                self.1.clear();
                current.clone_from(&key);
                true
            });
        }
        let receiver = self.0.subscribe();
        if *receiver.borrow() != key {
            return Err(closed());
        }
        Ok(receiver)
    }
    fn close(&self, lease: &SessionLease, view: &str) {
        let mut pending = self.2.lock().unwrap_or_else(|e| e.into_inner());
        if pending
            .as_ref()
            .is_some_and(|(s, id)| s == lease && id == view)
        {
            *pending = None;
        }
        self.0.send_if_modified(|current| {
            if current
                .as_ref()
                .is_some_and(|(owner, id)| owner == lease && id == view)
            {
                self.1.clear();
                *current = None;
                true
            } else {
                false
            }
        });
    }
}

fn closed() -> CommandError {
    CommandError::Authorization("nearby forum view closed".into())
}

fn post_id(value: &str) -> Result<[u8; 16], CommandError> {
    let mut id = [0; 16];
    hex::decode_to_slice(value, &mut id)
        .map_err(|_| CommandError::InvalidInput("invalid nearby post id".into()))?;
    Ok(id)
}

#[derive(Serialize)]
pub struct Board {
    discussions: bool,
    hosting: bool,
    sharing: bool,
    scope: ForumSharingScope,
    peers: Vec<String>,
    posts: Vec<NearbyPost>,
    more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<mesh_talk_core::node::NearbyWorkspace>,
}

#[derive(serde::Deserialize, Default)]
pub struct BoardQuery {
    post: Option<String>,
    recent: bool,
    author: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PersonalChange {
    Carry {
        device: String,
        id: String,
        revision: u64,
        enabled: bool,
        ticket: Option<String>,
    },
    Draft {
        previous: Option<String>,
        draft: Option<String>,
    },
    Read {
        author: String,
        id: String,
        revision: u64,
    },
}

#[tauri::command]
pub async fn nearby_personal(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    change: PersonalChange,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?;
    let lifetime = app.nearby_view.subscribe(admission.lease(), &view, false)?;
    admission
        .blocking(move |runtime, _| {
            if lifetime.has_changed().unwrap_or(true) {
                return Err(closed());
            }
            let node = runtime.handle();
            match change {
                PersonalChange::Carry {
                    device,
                    id,
                    revision,
                    enabled,
                    ticket,
                } => node.nearby_choose_carry_if(
                    &device,
                    post_id(&id)?,
                    revision,
                    enabled,
                    ticket.as_deref().map(post_id).transpose()?,
                    || !lifetime.has_changed().unwrap_or(true),
                )?,
                PersonalChange::Draft { previous, draft } => {
                    node.nearby_replace_draft(previous.as_deref(), draft.as_deref())?
                }
                PersonalChange::Read {
                    author,
                    id,
                    revision,
                } => node.nearby_mark_read(&author, post_id(&id)?, revision)?,
            }
            Ok(())
        })
        .await
}

#[tauri::command]
pub async fn nearby_board(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    open: Option<bool>,
    offset: Option<usize>,
    query: Option<BoardQuery>,
) -> Result<Board, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    if open.unwrap_or(false) {
        app.session()
            .matching(admission.lease(), |_| {
                app.nearby_view.reserve(admission.lease(), &view)
            })
            .map_err(CommandError::Authorization)??;
    }
    let admission = admission
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?;
    let lifetime = app
        .session()
        .matching(admission.lease(), |_| {
            app.nearby_view
                .subscribe(admission.lease(), &view, open.unwrap_or(false))
        })
        .map_err(CommandError::Authorization)??;
    admission
        .blocking(move |runtime, _| {
            if lifetime.has_changed().unwrap_or(true) {
                return Err(closed());
            }
            let node = runtime.handle();
            let query = query.unwrap_or_default();
            let (posts, more) = node.nearby_board_selection(
                offset.unwrap_or(0),
                query.recent,
                query.author.as_deref(),
                query.post.as_deref().map(post_id).transpose()?,
            )?;
            let board = Board {
                discussions: node.discussion_session().is_some(),
                hosting: node.nearby_hosting()?,
                workspace: open
                    .unwrap_or(false)
                    .then(|| node.nearby_workspace())
                    .transpose()?,
                sharing: node.nearby_sharing()?,
                scope: node.nearby_sharing_scope()?,
                peers: node.forum_peers(),
                posts,
                more,
            };
            if lifetime.has_changed().unwrap_or(true) {
                return Err(closed());
            }
            Ok(board)
        })
        .await
}

#[tauri::command]
pub async fn nearby_close(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    app.nearby_view.close(admission.lease(), &view);
    Ok(())
}

#[derive(Clone)]
struct ViewLifetime {
    feature: watch::Receiver<bool>,
    view: watch::Receiver<Option<(SessionLease, String)>>,
    lock: watch::Receiver<()>,
    session: watch::Receiver<()>,
}

impl ViewLifetime {
    fn capture(
        app: &AppState,
        admission: &RuntimeAdmission,
        view: &str,
    ) -> Result<Self, CommandError> {
        Ok(Self {
            view: app.nearby_view.subscribe(admission.lease(), view, false)?,
            lock: app.app_lock().subscribe_authorization()?,
            session: app.session().subscribe_changes(),
            feature: admission.feature_lease().ok_or_else(closed)?,
        })
    }
    async fn during<T>(
        &mut self,
        operation: impl std::future::Future<Output = Result<T, CommandError>>,
    ) -> Result<T, CommandError> {
        tokio::select! { biased;
            _=self.feature.changed()=>Err(closed()),
            _=self.view.changed()=>Err(closed()),
            _=self.lock.changed()=>Err(closed()),
            _=self.session.changed()=>Err(closed()),
            result=operation=>result,
        }
    }
}

#[derive(Serialize)]
pub struct Page {
    next: Option<i64>,
}

#[tauri::command]
pub async fn nearby_refresh(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    device: String,
    before: Option<i64>,
) -> Result<Page, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?;
    let mut lifetime = ViewLifetime::capture(&app, &admission, &view)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                lifetime
                    .during(async {
                        let node = runtime.handle();
                        let next = match before {
                            Some(cursor) => node.refresh_forum_page(&device, Some(cursor)).await?,
                            None => {
                                let next = node.refresh_forum_peer(&device).await?;
                                node.refresh_nearby_favorites_for(&device).await?;
                                next
                            }
                        };
                        admission.checked(runtime, || Ok(Page { next }))
                    })
                    .await
            })
        })
        .await
}

#[tauri::command]
pub async fn nearby_read(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    device: String,
    author: Option<String>,
    id: String,
) -> Result<NearbyEntry, CommandError> {
    let id = post_id(&id)?;
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?;
    let mut lifetime = ViewLifetime::capture(&app, &admission, &view)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                lifetime
                    .during(async {
                        let node = runtime.handle();
                        if let Some(author) = author.as_deref() {
                            let entry = node.nearby_read_author(author, id).await?;
                            return admission.checked(runtime, || Ok(entry));
                        }
                        if let Some(entry) = node.nearby_cached_entry(&device, id)?
                            && entry.current
                        {
                            return admission.checked(runtime, || Ok(entry));
                        }
                        let failure = if device == node.user_id() {
                            None
                        } else {
                            node.fetch_forum_body(&device, id).await.err()
                        };
                        admission.checked(runtime, || {
                            node.nearby_cached_entry(&device, id)?.ok_or_else(|| {
                                failure.map(CommandError::from).unwrap_or_else(|| {
                                    CommandError::InvalidInput("post body unavailable".into())
                                })
                            })
                        })
                    })
                    .await
            })
        })
        .await
}

#[tauri::command]
pub async fn nearby_share(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    enabled: bool,
) -> Result<(), CommandError> {
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .detached(move |runtime, admission| {
            Box::pin(async move {
                runtime
                    .handle()
                    .nearby_set_sharing_if(enabled, |commit| {
                        admission.authorize_accept(runtime, commit)
                    })
                    .await?;
                Ok(())
            })
        })
        .await
}

fn decode_forum_images(images: Option<Vec<String>>) -> Result<Vec<Vec<u8>>, CommandError> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use mesh_talk_core::node::{
        FORUM_MAX_IMAGE_BYTES as MAX_IMAGE_BYTES, FORUM_MAX_IMAGES as MAX_IMAGES,
    };
    let images = images.unwrap_or_default();
    if images.len() > MAX_IMAGES
        || images
            .iter()
            .any(|b| b.len() > 4 * MAX_IMAGE_BYTES.div_ceil(3))
    {
        return Err(CommandError::InvalidInput("Image limit exceeded".into()));
    }
    let bytes = images
        .iter()
        .map(|s| {
            STANDARD
                .decode(s)
                .map_err(|_| CommandError::InvalidInput("Invalid image encoding".into()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(bytes)
}

#[tauri::command]
pub async fn nearby_write(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    id: Option<String>,
    revision: Option<u64>,
    body: Option<String>,
    images: Option<Vec<String>>,
    markdown: Option<bool>,
    view: Option<String>,
    discussion: Option<ForumSharingScope>,
) -> Result<(), CommandError> {
    let id = id.as_deref().map(post_id).transpose()?;
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?;
    let lifetime = discussion
        .map(|_| ViewLifetime::capture(&app, &admission, view.as_deref().ok_or_else(closed)?))
        .transpose()?;
    admission
        .blocking(move |runtime, _| {
            let bytes = decode_forum_images(images)?;
            if let Some(scope) = discussion {
                let (Some(id), Some(0), Some(body)) = (id, revision, body.as_deref()) else {
                    return Err(CommandError::InvalidInput(
                        "Only new posts can open a discussion".into(),
                    ));
                };
                let visit = lifetime.as_ref().ok_or_else(closed)?;
                visit.ensure_current()?;
                let node = runtime.handle();
                visit
                    .bind(node.discussion_session().ok_or_else(closed)?)
                    .publish_selective(
                        id,
                        body,
                        &bytes,
                        markdown.unwrap_or(false),
                        discussion::audience(scope)?,
                    )?;
                visit.ensure_current()?;
                return Ok(());
            }
            Ok(runtime.handle().nearby_write_format(
                id,
                revision,
                body.as_deref(),
                &bytes,
                markdown.unwrap_or(false),
            )?)
        })
        .await
}

#[tauri::command]
pub async fn nearby_bookmark(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    device: String,
    id: String,
) -> Result<(), CommandError> {
    let id = post_id(&id)?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| Ok(runtime.handle().nearby_bookmark(&device, id)?))
        .await
}

#[tauri::command]
pub async fn nearby_stop_saved_carry(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    author: String,
    id: String,
) -> Result<(), CommandError> {
    let id = post_id(&id)?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| Ok(runtime.handle().nearby_stop_saved_carry(&author, id)?))
        .await
}

#[tauri::command]
pub async fn nearby_remove_bookmark(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    author: String,
    id: String,
    expected_note: String,
    expected_copy: Option<(u64, String)>,
) -> Result<bool, CommandError> {
    let id = post_id(&id)?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| {
            Ok(runtime.handle().nearby_compare_remove_bookmark(
                &author,
                id,
                &expected_note,
                expected_copy,
            )?)
        })
        .await
}

#[tauri::command]
pub async fn nearby_set_saved_note(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    author: String,
    id: String,
    expected: String,
    note: String,
) -> Result<bool, CommandError> {
    let id = post_id(&id)?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| {
            Ok(runtime
                .handle()
                .nearby_compare_saved_note(&author, id, &expected, &note)?)
        })
        .await
}

#[tauri::command]
pub async fn nearby_cache_bytes(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
) -> Result<i64, CommandError> {
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| Ok(runtime.handle().nearby_cache_bytes()?))
        .await
}

#[tauri::command]
pub async fn nearby_clear_cache(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
) -> Result<(), CommandError> {
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| Ok(runtime.handle().nearby_clear_cache()?))
        .await
}

#[tauri::command]
pub async fn nearby_favorites(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    offset: usize,
) -> Result<(Vec<NearbyFavorite>, bool), CommandError> {
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| Ok(runtime.handle().nearby_favorites(offset)?))
        .await
}

#[tauri::command]
pub async fn nearby_favorite(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    author: String,
    id: String,
) -> Result<Option<NearbyFavorite>, CommandError> {
    let id = post_id(&id)?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| Ok(runtime.handle().nearby_favorite(&author, id)?))
        .await
}

#[tauri::command]
pub async fn nearby_conflicts(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    id: String,
) -> Result<Vec<NearbyConflict>, CommandError> {
    let id = post_id(&id)?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| Ok(runtime.handle().nearby_conflicts(id)?))
        .await
}

#[tauri::command]
pub async fn nearby_conflict_images(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    id: String,
    head: String,
) -> Result<Vec<String>, CommandError> {
    let id = post_id(&id)?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| Ok(runtime.handle().nearby_conflict_images(id, &head)?))
        .await
}

#[tauri::command]
pub async fn nearby_resolve(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    id: String,
    heads: Vec<String>,
    body: String,
    markdown: Option<bool>,
    images: Option<Vec<String>>,
) -> Result<(), CommandError> {
    let id = post_id(&id)?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .blocking(move |runtime, _| {
            Ok(runtime.handle().nearby_resolve_with_images(
                id,
                heads,
                &body,
                markdown.unwrap_or(false),
                &decode_forum_images(images)?,
            )?)
        })
        .await
}

#[tauri::command]
pub async fn nearby_scope(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    scope: ForumSharingScope,
    hosting: Option<bool>,
) -> Result<(), CommandError> {
    RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?
        .detached(move |runtime, admission| {
            Box::pin(async move {
                if let Some(enabled) = hosting {
                    runtime
                        .handle()
                        .nearby_set_hosting_if(enabled, |commit| {
                            admission.authorize_accept(runtime, commit)
                        })
                        .await?;
                    return Ok(());
                }
                runtime
                    .handle()
                    .nearby_set_sharing_scope_if(scope, |commit| {
                        admission.authorize_accept(runtime, commit)
                    })
                    .await?;
                Ok(())
            })
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{desktop_session::SessionState, services::user::User};

    #[tokio::test]
    async fn replacing_or_closing_a_board_cancels_only_its_readers() {
        let session = SessionState::default();
        session.set(
            "token".into(),
            User {
                user_id: "alice".into(),
                name: "alice".into(),
                account_login_name: None,
                display_name: "Alice".into(),
                address: String::new(),
                created_at: 0,
                last_seen: 0,
                is_online: true,
            },
            String::new(),
        );
        let lease = session.capture().unwrap();
        let grant = dropped_image::DroppedImages::default();
        let (lock_signal, allowed) = watch::channel(());
        let path = std::path::PathBuf::from("sample.jpg");
        let paths = std::slice::from_ref(&path);
        grant.record((lease.clone(), "first".into()), allowed.clone(), paths);
        assert!(grant.consume(&lease, "different", &path).is_err());
        assert!(
            grant
                .consume(&lease, "first", std::path::Path::new("other.jpg"))
                .is_err()
        );
        grant.consume(&lease, "first", &path).unwrap();
        assert!(grant.consume(&lease, "first", &path).is_err());
        grant.record((lease.clone(), "first".into()), allowed, paths);
        lock_signal.send_replace(());
        assert!(grant.consume(&lease, "first", &path).is_err());
        let views = NearbyView::default();
        views.reserve(&lease, "first").unwrap();
        assert!(views.reserve(&lease, "").is_err());
        assert!(views.reserve(&lease, &"x".repeat(129)).is_err());
        let lock = crate::app_lock::AppLock::default();
        let (_feature, feature) = watch::channel(true);
        let mut lifetime = ViewLifetime {
            feature,
            view: views.subscribe(&lease, "first", true).unwrap(),
            lock: lock.subscribe_authorization().unwrap(),
            session: session.subscribe_changes(),
        };
        views.reserve(&lease, "delayed").unwrap();
        views.reserve(&lease, "second").unwrap();
        let replacement = views.subscribe(&lease, "second", true).unwrap();
        assert!(views.subscribe(&lease, "delayed", true).is_err());
        views.reserve(&lease, "cancelled").unwrap();
        views.close(&lease, "cancelled");
        assert!(views.subscribe(&lease, "cancelled", true).is_err());
        assert!(!replacement.has_changed().unwrap());
        views.close(&lease, "first");
        assert!(matches!(
            lifetime
                .during(std::future::pending::<Result<(), CommandError>>())
                .await,
            Err(CommandError::Authorization(_))
        ));
        assert!(!replacement.has_changed().unwrap());
        views.close(&lease, "second");
        assert!(replacement.has_changed().unwrap());
        assert!(views.subscribe(&lease, "second", false).is_err());
    }
}

#[tauri::command]
pub async fn nearby_watch(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    updates: tauri::ipc::Channel<Option<String>>,
    discussion: tauri::ipc::Channel<()>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?;
    let mut lifetime = ViewLifetime::capture(&app, &admission, &view)?;
    let (mut changes, mut views) = admission
        .blocking(|runtime, _| {
            let node = runtime.handle();
            Ok((
                node.forum_reader().ok_or_else(closed)?.subscribe(),
                node.discussion_session()
                    .map(|session| session.subscribe_views()),
            ))
        })
        .await?;
    lifetime
        .during(async move {
            // Subscribe first, then invalidate any local read that raced setup.
            if views.is_some() && discussion.send(()).is_err() {
                return Ok(());
            }
            loop {
                let event = tokio::select! {
                    state = async {
                        match &mut views {
                            Some(views) => views.changed().await,
                            None => std::future::pending().await,
                        }
                    } => {
                        if state.is_err() || discussion.send(()).is_err() {
                            return Ok(());
                        }
                        continue;
                    }
                    event = changes.recv() => event,
                };
                let device = match event {
                    Ok(device) => Some(device),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
                };
                if updates.send(device).is_err() {
                    return Ok(());
                }
            }
        })
        .await
}

#[derive(Serialize)]
pub struct MomentFeed {
    posts: Vec<mesh_talk_core::node::Moment>,
    peers: Vec<String>,
    readers: usize,
    recipients: Vec<(String, String)>,
    audience: String,
    more: bool,
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Preserve the existing flat IPC fields.
pub async fn moment_feed(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    open: bool,
    offset: usize,
    author: Option<String>,
    include_peers: Option<bool>,
) -> Result<MomentFeed, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    if open {
        app.session()
            .matching(admission.lease(), |_| {
                app.nearby_view.reserve(admission.lease(), &view)
            })
            .map_err(CommandError::Authorization)??;
    }
    let admission = admission
        .for_feature(mesh_talk_core::node::OptionalFeature::Moments)
        .await?;
    let lifetime = app
        .session()
        .matching(admission.lease(), |_| {
            app.nearby_view.subscribe(admission.lease(), &view, open)
        })
        .map_err(CommandError::Authorization)??;
    admission
        .blocking(move |runtime, _| {
            if lifetime.has_changed().unwrap_or(true) {
                return Err(closed());
            }
            let node = runtime.handle();
            let (posts, more) = node.moment_page(offset, author.as_deref())?;
            let (recipients, audience) = node.moment_audience();
            Ok(MomentFeed {
                posts,
                more,
                peers: if offset == 0
                    && author.as_deref() != Some("me")
                    && include_peers.unwrap_or(true)
                {
                    node.moment_peers()
                } else {
                    vec![]
                },
                readers: recipients.len(),
                recipients,
                audience,
            })
        })
        .await
}

#[tauri::command]
pub async fn moment_write(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    body: Option<mesh_talk_core::node::MomentBody>,
    remove: Option<String>,
    audience: Option<String>,
    request: Option<String>,
) -> Result<&'static str, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Moments)
        .await?;
    let lifetime = ViewLifetime::capture(&app, &admission, &view)?;
    admission
        .blocking(move |runtime, _| {
            if lifetime.view.has_changed().unwrap_or(true) {
                return Err(closed());
            }
            let node = runtime.handle();
            match (body, remove, audience, request) {
                (Some(body), None, Some(expected), Some(request)) => {
                    Ok(node.submit_moment(body, &expected, &request)?)
                }
                (None, Some(id), _, _) => {
                    node.delete_moment(&id)?;
                    Ok("deleted")
                }
                _ => Err(CommandError::InvalidInput("invalid moment action".into())),
            }
        })
        .await
}

#[tauri::command]
pub async fn moment_refresh(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    device: String,
) -> Result<(bool, bool), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Moments)
        .await?;
    let mut lifetime = ViewLifetime::capture(&app, &admission, &view)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                Box::pin(lifetime.during(async {
                    let outcome = runtime.handle().refresh_moments(&device).await?;
                    admission.checked(runtime, || Ok(outcome))
                }))
                .await
            })
        })
        .await
}
