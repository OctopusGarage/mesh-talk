//! Call setup runs only after a foreground decision. The authenticated
//! Core office lookup owns the network. No URLs or credentials are stored.
use super::{MobileError, MobileSession, Result, State};
use mesh_talk_app::call_ice::{CallIceServer, available_ice_servers};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

#[derive(uniffi::Record)]
pub struct CallIceEndpoint {
    pub urls: Vec<String>,
    pub username: Option<String>,
    pub credential: Option<String>,
}

#[derive(uniffi::Object)]
pub struct CallIceSetup {
    task: tokio::task::AbortHandle,
    retired: AtomicBool,
    start: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    reply: Mutex<Option<mpsc::Receiver<Vec<CallIceServer>>>>,
    ready: Mutex<Option<Vec<CallIceServer>>>,
}

#[uniffi::export]
impl CallIceSetup {
    /// Wait on a blocking host worker, never on the profile dispatcher.
    pub fn wait_for_reply(&self) -> Result<()> {
        let rx = self
            .reply
            .try_lock()
            .map_err(|_| MobileError::Busy)?
            .take()
            .ok_or(MobileError::Conflict)?;
        // Reserve the task first. Only a still-current call waiting for
        // setup can release the network operation on its blocking worker.
        if self.retired.load(Ordering::Acquire) {
            return Err(MobileError::Conflict);
        }
        self.start
            .try_lock()
            .map_err(|_| MobileError::Busy)?
            .take()
            .ok_or(MobileError::Conflict)?
            .send(())
            .map_err(|_| MobileError::Network)?;
        let sites = rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| MobileError::Network)?;
        if self.retired.load(Ordering::Acquire) {
            return Err(MobileError::Conflict);
        }
        *self.ready.lock().map_err(|_| MobileError::Unavailable)? = Some(sites);
        Ok(())
    }

    pub fn cancel(&self) {
        self.retired.store(true, Ordering::Release);
        self.task.abort();
    }
}

impl Drop for CallIceSetup {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl State {
    pub(super) fn retire_ice(&mut self) {
        if let Some(setup) = std::mem::take(&mut self.call_ice).upgrade() {
            setup.cancel();
        }
    }

    fn ice_allowed(&self) -> bool {
        self.lan.is_some()
            && !self.node.physical_lan_only()
            && self.offices.enabled
            && self.offices.send
            && !self.offices.call_issuers.is_empty()
    }
}

#[uniffi::export]
impl MobileSession {
    /// A single foreground call owns one setup with up to two issuer requests.
    /// Neither a routed message nor the remote SDP may supply an issuer.
    pub fn begin_call_ice(&self) -> Result<Option<Arc<CallIceSetup>>> {
        self.access(|s, runtime| {
            s.lan.as_ref().ok_or(MobileError::Network)?;
            if !s.ice_allowed() {
                return Ok(None);
            }
            s.retire_ice();
            let node = s.node.clone();
            let issuers = s.offices.call_issuers.clone();
            let (send, reply) = mpsc::sync_channel(1);
            let (start, go) = tokio::sync::oneshot::channel();
            let work = runtime.spawn(async move {
                if !matches!(
                    tokio::time::timeout(Duration::from_secs(5), go).await,
                    Ok(Ok(()))
                ) {
                    return;
                }
                let request = |index: usize| {
                    let node = node.clone();
                    let id = issuers.get(index).cloned();
                    async move {
                        tokio::time::timeout(
                            Duration::from_secs(3),
                            node.call_turn_credentials(&id?),
                        )
                        .await
                        .ok()
                        .flatten()
                    }
                };
                let (one, two) = tokio::join!(request(0), request(1));
                let _ = send.try_send(available_ice_servers([one, two]));
            });
            let setup = Arc::new(CallIceSetup {
                task: work.abort_handle(),
                retired: AtomicBool::new(false),
                start: Mutex::new(Some(start)),
                reply: Mutex::new(Some(reply)),
                ready: Mutex::new(None),
            });
            s.lan
                .as_mut()
                .ok_or(MobileError::Network)?
                .register_host_task(work);
            s.call_ice = Arc::downgrade(&setup);
            Ok(Some(setup))
        })
    }

    /// Only the same network session with an uninterrupted grant can
    /// consume the response, even across a quick disable and re-enable.
    pub fn finish_call_ice(&self, setup: Arc<CallIceSetup>) -> Result<Vec<CallIceEndpoint>> {
        self.access(|s, _| {
            if !s.ice_allowed()
                || !s.call_ice.ptr_eq(&Arc::downgrade(&setup))
                || setup.retired.load(Ordering::Acquire)
            {
                return Err(MobileError::Conflict);
            }
            let endpoints = setup
                .ready
                .try_lock()
                .map_err(|_| MobileError::Busy)?
                .take()
                .ok_or(MobileError::Unavailable)?;
            s.retire_ice();
            Ok(endpoints
                .into_iter()
                .map(|site| CallIceEndpoint {
                    urls: site.urls,
                    username: site.username,
                    credential: site.credential,
                })
                .collect())
        })
    }
}
