//! Commands for the active Nearby Posts board. A view lifetime owns its network requests.
use super::NodeState;
use crate::{
    commands::CommandError,
    runtime_admission::RuntimeAdmission,
    state::{AppState, SessionLease},
};
use mesh_talk_core::node::{NearbyEntry, NearbyPost};
use serde::Serialize;
use tokio::sync::watch;

#[derive(Clone, Default)]
pub(crate) struct NearbyView(watch::Sender<Option<(SessionLease, String)>>);

impl NearbyView {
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
            self.0.send_if_modified(|current| {
                if current == &key {
                    return false;
                }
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
        self.0.send_if_modified(|current| {
            if current
                .as_ref()
                .is_some_and(|(owner, id)| owner == lease && id == view)
            {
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
    sharing: bool,
    peers: Vec<String>,
    posts: Vec<NearbyPost>,
    more: bool,
}

#[tauri::command]
pub async fn nearby_board(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    open: Option<bool>,
    offset: Option<usize>,
) -> Result<Board, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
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
            let (posts, more) = node.nearby_page(offset.unwrap_or(0))?;
            let board = Board {
                sharing: node.nearby_sharing()?,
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

struct ViewLifetime {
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
        })
    }
    async fn during<T>(
        &mut self,
        operation: impl std::future::Future<Output = Result<T, CommandError>>,
    ) -> Result<T, CommandError> {
        tokio::select! { biased;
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
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let mut lifetime = ViewLifetime::capture(&app, &admission, &view)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                lifetime
                    .during(async {
                        let node = runtime.handle();
                        let next = match before {
                            Some(cursor) => node.refresh_forum_page(&device, Some(cursor)).await?,
                            None => node.refresh_forum_peer(&device).await?,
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
    id: String,
) -> Result<NearbyEntry, CommandError> {
    let id = post_id(&id)?;
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let mut lifetime = ViewLifetime::capture(&app, &admission, &view)?;
    admission
        .detached(move |runtime, admission| {
            Box::pin(async move {
                lifetime
                    .during(async {
                        let node = runtime.handle();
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

#[tauri::command]
pub async fn nearby_write(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    id: Option<String>,
    revision: Option<u64>,
    body: Option<String>,
) -> Result<(), CommandError> {
    let id = id.as_deref().map(post_id).transpose()?;
    RuntimeAdmission::capture(&app, &state, &owner)?
        .blocking(move |runtime, _| {
            Ok(runtime
                .handle()
                .nearby_write(id, revision, body.as_deref())?)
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
        let views = NearbyView::default();
        let lock = crate::app_lock::AppLock::default();
        let mut lifetime = ViewLifetime {
            view: views.subscribe(&lease, "first", true).unwrap(),
            lock: lock.subscribe_authorization().unwrap(),
            session: session.subscribe_changes(),
        };
        let replacement = views.subscribe(&lease, "second", true).unwrap();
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
