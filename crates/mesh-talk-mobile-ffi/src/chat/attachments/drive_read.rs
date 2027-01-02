//! Only an explicit selection starts network work. Core checks the
//! authenticated device, the exact revision and access again on GET.
use super::*;
use mesh_talk_core::node::{DriveAction, DriveSource, OptionalFeature};
use std::{path::PathBuf, sync::mpsc, time::Duration};

#[derive(uniffi::Record, Clone)]
pub struct DrivePeer {
    pub account: String,
    pub device: String,
    pub name: String,
}

#[derive(uniffi::Record)]
pub struct DrivePeers {
    pub peers: Vec<DrivePeer>,
    pub more: bool,
}

#[derive(uniffi::Record, Clone, PartialEq)]
pub struct SharedDriveFile {
    pub id: String,
    pub name: String,
    pub revision: i64,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(uniffi::Record)]
pub struct SharedDrivePage {
    pub files: Vec<SharedDriveFile>,
    pub more: bool,
    pub paused: bool,
}

struct CopyTarget {
    selection: SharedDriveFile,
    path: PathBuf,
    lease: Arc<MobileTransfer>,
}

struct Prepared {
    page: SharedDrivePage,
    copy: Option<CopyTarget>,
}

#[derive(uniffi::Object)]
pub struct DriveRead {
    task: tokio::task::AbortHandle,
    cancelled: AtomicBool,
    source: DrivePeer,
    reply: Mutex<Option<mpsc::Receiver<Result<Prepared>>>>,
    ready: Mutex<Option<Prepared>>,
}

#[uniffi::export]
impl DriveRead {
    /// Called on a blocking worker with neither session nor dispatcher held.
    pub fn wait_for_reply(&self) -> Result<()> {
        let rx = self
            .reply
            .try_lock()
            .map_err(|_| MobileError::Busy)?
            .take()
            .ok_or(MobileError::Conflict)?;
        let done = rx
            .recv_timeout(Duration::from_secs(315))
            .map_err(|_| MobileError::Network)??;
        self.ensure_active()?;
        *self.ready.lock().map_err(|_| MobileError::Unavailable)? = Some(done);
        Ok(())
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.task.abort();
    }
}

impl DriveRead {
    fn ensure_active(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(MobileError::Locked);
        }
        Ok(())
    }
}

impl Drop for DriveRead {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl State {
    fn drive_sources(&mut self) -> Result<Vec<DrivePeer>> {
        if self.lan.is_none() {
            return Err(MobileError::Network);
        }
        let mut peers = Vec::new();
        for peer in self.node.cached_peer_snapshot().map_err(unavailable)? {
            let Some(account) = peer.account_id else {
                continue;
            };
            if peer.post_office || key(&account).is_err() || self.contact_excluded(&account)? {
                continue;
            }
            let device = peer.public.user_id();
            if device != self.node.user_id() {
                peers.push(DrivePeer {
                    account,
                    device,
                    name: peer.name,
                });
            }
        }
        peers.sort_unstable_by(|a, b| a.device.cmp(&b.device));
        Ok(peers)
    }

    fn check_drive_source(&mut self, peer: &DrivePeer) -> Result<()> {
        if self
            .drive_sources()?
            .iter()
            .any(|p| p.account == peer.account && p.device == peer.device)
        {
            Ok(())
        } else {
            Err(MobileError::Unavailable)
        }
    }

    pub(crate) fn retire_drive_read(&mut self) {
        if let Some(read) = std::mem::take(&mut self.drive_read).upgrade() {
            read.cancel();
        }
        self.node
            .set_optional_feature(OptionalFeature::Drive, false);
    }

    fn prepare_drive_copy(&mut self, selection: SharedDriveFile) -> Result<CopyTarget> {
        if selection.size > MAX_BYTES || selection.sha256.is_none() || selection.revision < 1 {
            return Err(MobileError::InvalidInput);
        }
        mesh_talk_core::node::DriveEntry::validate_name(&selection.name).map_err(unavailable)?;
        let dir = self.stage_dir()?;
        let path = dir.path().join(&selection.name);
        Ok(CopyTarget {
            selection,
            path,
            lease: self.stream(dir, None, None),
        })
    }
}

async fn prepare(
    node: Arc<mesh_talk_core::node::Node>,
    peer: DrivePeer,
    offset: u32,
    copy: Option<CopyTarget>,
) -> Result<Prepared> {
    let page = node
        .drive_browse(&peer.account, &peer.device, offset)
        .await
        .map_err(unavailable)?;
    let page = SharedDrivePage {
        files: page
            .entries
            .into_iter()
            .map(|row| SharedDriveFile {
                id: row.id,
                revision: row.revision,
                name: row.name,
                size: row.size,
                sha256: row.sha256,
            })
            .collect(),
        more: page.more,
        paused: page.sharing_disabled,
    };
    if let Some(target) = &copy {
        let file = &target.selection;
        if !page.files.contains(file) {
            return Err(MobileError::Conflict);
        }
        let source = DriveSource {
            source: peer.account,
            device: peer.device,
            id: file.id.clone(),
            revision: file.revision,
        };
        node.drive_fetch_exact(
            source,
            file.sha256.clone().ok_or(MobileError::InvalidInput)?,
            file.size,
            &target.path,
            |commit| target.lease.authorize(commit),
        )
        .await
        .map_err(unavailable)?;
    }
    Ok(Prepared { page, copy })
}

#[uniffi::export]
impl MobileSession {
    pub fn drive_peers(&self, offset: u32) -> Result<DrivePeers> {
        self.access(|s, _| {
            let mut peers: Vec<_> = s
                .drive_sources()?
                .into_iter()
                .skip(offset as usize)
                .take(51)
                .collect();
            let more = peers.len() > 50;
            peers.truncate(50);
            Ok(DrivePeers { peers, more })
        })
    }

    pub fn begin_drive_read(
        &self,
        peer: DrivePeer,
        offset: u32,
        file: Option<SharedDriveFile>,
    ) -> Result<Arc<DriveRead>> {
        if offset >= 16_384 {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, runtime| {
            s.check_drive_source(&peer)?;
            s.retire_drive_read();
            let copy = file.map(|f| s.prepare_drive_copy(f)).transpose()?;
            let node = s.node.clone();
            node.set_optional_feature(OptionalFeature::Drive, true);
            let source = peer.clone();
            let (send, reply) = mpsc::sync_channel(1);
            let work = runtime.spawn(async move {
                let result = prepare(node, peer, offset, copy).await;
                let _ = send.try_send(result);
            });
            let request = Arc::new(DriveRead {
                task: work.abort_handle(),
                cancelled: AtomicBool::new(false),
                source,
                reply: Mutex::new(Some(reply)),
                ready: Mutex::new(None),
            });
            s.lan
                .as_mut()
                .ok_or(MobileError::Network)?
                .register_host_task(work);
            s.drive_read = Arc::downgrade(&request);
            Ok(request)
        })
    }

    pub fn finish_drive_read(&self, request: Arc<DriveRead>) -> Result<SharedDrivePage> {
        self.access(|s, _| {
            if !s.drive_read.ptr_eq(&Arc::downgrade(&request)) {
                return Err(MobileError::Locked);
            }
            request.ensure_active()?;
            let done = request
                .ready
                .try_lock()
                .map_err(|_| MobileError::Busy)?
                .take()
                .ok_or(MobileError::Conflict)?;
            s.check_drive_source(&request.source)?;
            if let Some(copy) = done.copy {
                if !s.transfer.ptr_eq(&Arc::downgrade(&copy.lease)) {
                    return Err(MobileError::Locked);
                }
                s.node
                    .drive(
                        DriveAction::Import {
                            parent: String::new(),
                            path: copy.path,
                        },
                        |commit| {
                            request.ensure_active().map_err(|_| {
                                NodeError::Authorization("drive read retired".into())
                            })?;
                            copy.lease.authorize(commit)
                        },
                    )
                    .map_err(unavailable)?;
            }
            s.retire_drive_read();
            Ok(done.page)
        })
    }
}
