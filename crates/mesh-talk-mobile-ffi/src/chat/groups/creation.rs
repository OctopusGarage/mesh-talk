//! Only peer verification waits on the network. A participant owns the
//! task through retirement, even when the foreign caller leaves the screen.
use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver},
};

struct CreationWait {
    start: tokio::sync::oneshot::Sender<()>,
    result: Receiver<Result<String>>,
}

#[derive(uniffi::Object)]
pub struct MobileGroupCreation {
    wait: Mutex<Option<CreationWait>>,
    live: std::sync::Weak<AtomicBool>,
    task: tokio::task::AbortHandle,
}

impl Drop for MobileGroupCreation {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[uniffi::export]
impl MobileGroupCreation {
    /// Use a separate background waiter. Holding the serial session queue
    /// here would prevent lock and disconnect from retiring the participant.
    pub fn finish(&self) -> Result<String> {
        let CreationWait { start, result } = self
            .wait
            .lock()
            .map_err(unavailable)?
            .take()
            .ok_or(MobileError::Unavailable)?;
        // The UI checks the session and the screen before starting the
        // waiter. Dropping a handle in transit never starts an invitation.
        start.send(()).map_err(unavailable)?;
        result.recv().map_err(unavailable)?
    }

    pub fn cancel(&self) {
        if self
            .live
            .upgrade()
            .is_some_and(|live| live.swap(false, Ordering::AcqRel))
        {
            self.task.abort();
        }
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn begin_group(
        &self,
        name: String,
        members: Vec<String>,
    ) -> Result<Arc<MobileGroupCreation>> {
        self.start_group(name, members, None)
    }

    pub fn begin_temporary_group(
        &self,
        name: String,
        members: Vec<String>,
        rule: TemporaryRule,
    ) -> Result<Arc<MobileGroupCreation>> {
        self.start_group(name, members, Some(rule))
    }
}

impl MobileSession {
    fn start_group(
        &self,
        name: String,
        members: Vec<String>,
        rule: Option<TemporaryRule>,
    ) -> Result<Arc<MobileGroupCreation>> {
        let name = title(&name)?;
        if !(1..=255).contains(&members.len()) {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, runtime| {
            let node = s.node.clone();
            let temporary = rule
                .map(|value| value.resolve(node.expiry_now()))
                .transpose()?;
            let me = node.account_id();
            let mut unique = std::collections::BTreeSet::new();
            for member in &members {
                key(member)?;
                if member == &me || !unique.insert(member) {
                    return Err(MobileError::InvalidInput);
                }
            }
            let participant = s.lan.as_mut().ok_or(MobileError::Network)?;
            if s.group_creation.upgrade().is_some() {
                return Err(MobileError::Busy);
            }
            let admission = Arc::new(AtomicBool::new(true));
            let live = Arc::downgrade(&admission);
            s.group_creation = live.clone();
            let (sender, receiver) = mpsc::sync_channel(1);
            let (start, ready) = tokio::sync::oneshot::channel();
            let work = runtime.spawn(async move {
                if ready.await.is_err() || !admission.load(Ordering::Acquire) {
                    return;
                }
                let result = node
                    .create_account_chat_if(&name, members, temporary, |commit| {
                        // One winner between the actor's commit and revocation.
                        // A commit that already won is joined by participant.stop.
                        if !admission.swap(false, Ordering::AcqRel) {
                            return Err(NodeError::Authorization("group creation retired".into()));
                        }
                        commit()
                    })
                    .await
                    .map(|id| hex::encode(id.as_bytes()))
                    .map_err(unavailable);
                drop(admission);
                let _ = sender.try_send(result);
            });
            let task = work.abort_handle();
            participant.register_host_task(work);
            Ok(Arc::new(MobileGroupCreation {
                wait: Mutex::new(Some(CreationWait {
                    start,
                    result: receiver,
                })),
                live,
                task,
            }))
        })
    }
}
