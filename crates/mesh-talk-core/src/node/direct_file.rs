//! Single-device live transfers. No outbox, replicas, retry, or persisted progress.
use super::Node;
use crate::{discovery::roster::PeerRecord, transport::SecureChannel};
use serde::Serialize;
use std::{
    collections::VecDeque,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{net::TcpStream, sync::oneshot, time::timeout};
use uuid::Uuid;
mod body;
#[cfg(test)]
mod tests;

pub(super) const PREFIX: &[u8] = b"mesh-talk-live-file-v1\0";
const ACCEPT: &[u8] = b"accept";
const ACCEPT_ENCRYPTED: &[u8] = b"accept-noise";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Protection {
    #[default]
    Encrypted,
    Plaintext,
}

impl Protection {
    fn acceptance(self) -> &'static [u8] {
        match self {
            Self::Encrypted => ACCEPT_ENCRYPTED,
            Self::Plaintext => ACCEPT,
        }
    }

    // Old receivers only understand 0 and 1 and reject all other offers.
    fn flags(self, checksum: bool) -> u8 {
        u8::from(checksum) | if self == Self::Encrypted { 2 } else { 0 }
    }

    fn parse(flags: u8) -> Option<(Self, bool)> {
        match flags {
            0 | 1 => Some((Self::Plaintext, flags == 1)),
            2 | 3 => Some((Self::Encrypted, flags == 3)),
            _ => None,
        }
    }
}
const SAVED: &[u8] = b"saved";
const IDLE: Duration = Duration::from_secs(30);
const DECISION: Duration = Duration::from_secs(120);
type Channel = SecureChannel<TcpStream>;
/// The desktop rechecks the exact installed session and lock revision at
/// each body turn and holds them through the final no-clobber publication.
pub type Authority =
    Arc<dyn Fn(&mut dyn FnMut() -> io::Result<()>) -> io::Result<()> + Send + Sync>;
type Choice = Option<(PathBuf, Authority)>;
type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Serialize, Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: Uuid,
    pub device: String,
    pub account: String,
    pub peer: String,
    pub incoming: bool,
    pub name: String,
    pub size: u64,
    pub protection: Protection,
    pub checksum: bool,
    pub done: u64,
    pub phase: &'static str,
}

struct Entry {
    view: Transfer,
    decision: Option<oneshot::Sender<Choice>>,
    cancel: Option<oneshot::Sender<()>>,
}
#[derive(Default)]
struct State {
    entries: VecDeque<Entry>,
    wake: Option<Wake>,
}
#[derive(Default)]
pub(super) struct Transfers(Mutex<State>);

impl Transfers {
    pub(super) fn stop(&self) {
        let mut state = self.0.lock().unwrap();
        state.wake = None;
        state.entries.clear();
    }
    fn wake(&self) {
        let wake = self.0.lock().unwrap().wake.clone();
        if let Some(wake) = wake {
            wake()
        }
    }
    fn register(
        &self,
        view: Transfer,
        decision: Option<oneshot::Sender<Choice>>,
    ) -> io::Result<oneshot::Receiver<()>> {
        let (cancel, rx) = oneshot::channel();
        let mut state = self.0.lock().unwrap();
        let active = state.entries.iter().filter(|e| e.cancel.is_some());
        if state.wake.is_none()
            || active.clone().count() >= 4
            || active
                .into_iter()
                .any(|e| e.view.device == view.device && e.view.incoming == view.incoming)
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if state.entries.len() >= 12 {
            let index = state
                .entries
                .iter()
                .position(|e| e.cancel.is_none())
                .ok_or_else(invalid)?;
            state.entries.remove(index);
        }
        state.entries.push_back(Entry {
            view,
            decision,
            cancel: Some(cancel),
        });
        drop(state);
        self.wake();
        Ok(rx)
    }
    fn update(&self, id: Uuid, phase: &'static str, done: Option<u64>, terminal: bool) {
        let mut state = self.0.lock().unwrap();
        let Some(e) = state.entries.iter_mut().find(|e| e.view.id == id) else {
            return;
        };
        if e.view.phase == "cancelled" {
            return;
        }
        e.view.phase = phase;
        if let Some(done) = done {
            e.view.done = done;
        }
        if terminal {
            e.cancel = None;
            e.decision = None;
        }
        drop(state);
        self.wake();
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid direct transfer")
}
fn validate(name: &str, size: u64) -> io::Result<()> {
    if name.is_empty()
        || name.len() > 255
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
        || matches!(name, "." | "..")
        || size > crate::file::MAX_TRANSFER_BYTES
    {
        return Err(invalid());
    }
    Ok(())
}
fn eligible(p: &PeerRecord, account: &str) -> bool {
    p.account_id.as_deref() == Some(account)
        && !p.post_office
        && p.routes.iter().any(|r| {
            p.direct_discovery_deadline(r.addr)
                .is_some_and(|d| d > Instant::now())
        })
}

impl Node {
    /// Only a participant with a live host can receive offers. Notifications
    /// carry no paths or metadata. Hosts re-read their own bounded projection.
    pub fn enable_direct_files(&self, wake: Wake) {
        self.direct_files.0.lock().unwrap().wake = Some(wake);
    }
    pub(super) fn direct_file_endpoint(
        &self,
        expected: &crate::identity::device::PublicIdentity,
        account: &str,
        addr: std::net::SocketAddr,
        network: u64,
    ) -> bool {
        if *self.network_changes.borrow() != network {
            return false;
        }
        self.roster
            .lock()
            .unwrap()
            .get(&expected.user_id())
            .is_some_and(|peer| {
                peer.public == *expected
                    && !peer.post_office
                    && peer.account_id.as_deref() == Some(account)
                    && peer
                        .direct_discovery_deadline(addr)
                        .is_some_and(|d| d > Instant::now())
            })
    }
    fn direct_identity_allowed(
        &self,
        public: &crate::identity::device::PublicIdentity,
        account: &str,
    ) -> bool {
        *public != self.identity.public()
            && (account != self.account_id() || self.certified_sibling(public))
    }
    pub fn direct_file_devices(&self, account: &str) -> Vec<Device> {
        let peers = self.roster.lock().unwrap().peers();
        peers
            .into_iter()
            .filter(|p| {
                eligible(p, account)
                    && self.direct_identity_allowed(&p.public, account)
                    && self.known_account_allowed(&p.public)
                    && self.personal_peer_allowed(&p.public, None)
            })
            .map(|p| Device {
                id: p.public.user_id(),
                name: p.name,
            })
            .collect()
    }
    pub fn direct_file_transfers(&self) -> Vec<Transfer> {
        self.direct_files
            .0
            .lock()
            .unwrap()
            .entries
            .iter()
            .map(|e| e.view.clone())
            .collect()
    }
    pub fn answer_direct_file(&self, id: Uuid, choice: Choice) -> io::Result<()> {
        let mut state = self.direct_files.0.lock().unwrap();
        let e = state
            .entries
            .iter_mut()
            .find(|e| e.view.id == id)
            .ok_or_else(invalid)?;
        let tx = e.decision.take().ok_or_else(invalid)?;
        e.view.phase = if choice.is_some() {
            "connecting"
        } else {
            "declined"
        };
        tx.send(choice).map_err(|_| invalid())?;
        drop(state);
        self.direct_files.wake();
        Ok(())
    }
    pub fn cancel_direct_file(&self, id: Uuid) -> io::Result<()> {
        let mut state = self.direct_files.0.lock().unwrap();
        let i = state
            .entries
            .iter()
            .position(|e| e.view.id == id)
            .ok_or_else(invalid)?;
        let e = &mut state.entries[i];
        // Publication and a decline are irreversible. Dismissing either must
        // not interrupt the corresponding receipt while it is still in flight.
        if e.cancel.is_some() && matches!(e.view.phase, "saved" | "declined") {
            return Ok(());
        }
        if let Some(cancel) = e.cancel.take() {
            e.view.phase = "cancelled";
            e.decision = None;
            let _ = cancel.send(());
        } else {
            state.entries.remove(i);
        }
        drop(state);
        self.direct_files.wake();
        Ok(())
    }

    pub async fn start_direct_file(
        self: &Arc<Self>,
        account: String,
        device: String,
        path: PathBuf,
        protection: Protection,
        checksum: bool,
        auth: Authority,
    ) -> io::Result<Uuid> {
        let permit = self.runtime_work.admit().ok_or_else(invalid)?;
        let network = *self.network_changes.borrow();
        let peer = self
            .roster
            .lock()
            .unwrap()
            .get(&device)
            .cloned()
            .ok_or_else(invalid)?;
        if !self.direct_identity_allowed(&peer.public, &account)
            || !eligible(&peer, &account)
            || !self.known_account_allowed(&peer.public)
            || !self.personal_peer_allowed(&peer.public, None)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let addr = peer
            .routes
            .iter()
            .find(|r| {
                peer.direct_discovery_deadline(r.addr)
                    .is_some_and(|d| d > Instant::now())
            })
            .ok_or_else(invalid)?
            .addr;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(invalid)?
            .to_owned();
        auth(&mut || Ok(()))?;
        let meta = tokio::fs::metadata(&path).await?;
        if !meta.is_file() {
            return Err(invalid());
        }
        let size = meta.len();
        validate(&name, size)?;
        let id = Uuid::new_v4();
        let view = Transfer {
            id,
            device,
            account,
            peer: peer.name,
            incoming: false,
            name,
            size,
            protection,
            checksum,
            done: 0,
            phase: "connecting",
        };
        auth(&mut || Ok(()))?;
        let cancel = self.direct_files.register(view.clone(), None)?;
        let node = self.clone();
        let task = async move {
            let upload = async {
                let Ok(Ok(mut channel)) = timeout(
                    Duration::from_secs(8),
                    node.privacy_dial_direct_file(addr, &peer.public, &view.account, network),
                )
                .await
                else {
                    return Ok("offline");
                };
                node.check_direct(&channel, &view.account)?;
                let connected = channel.tcp_peer_addr()?;
                let file = tokio::fs::File::open(path).await?;
                let before = file.metadata().await?;
                if !before.is_file()
                    || before.len() != size
                    || before.modified()? != meta.modified()?
                {
                    return Err(invalid());
                }
                auth(&mut || Ok(()))?;
                if !node.direct_file_endpoint(&peer.public, &view.account, connected, network) {
                    return Ok("offline");
                }
                let offer = [
                    PREFIX,
                    &[protection.flags(checksum)],
                    &size.to_be_bytes(),
                    view.name.as_bytes(),
                ]
                .concat();
                channel.send(&offer).await.map_err(io::Error::other)?;
                node.direct_files.update(id, "waiting", None, false);
                let response = timeout(DECISION + Duration::from_secs(5), channel.recv())
                    .await?
                    .map_err(io::Error::other)?;
                if response == b"decline" {
                    return Ok("declined");
                }
                if *node.network_changes.borrow() != network {
                    return Ok("offline");
                }
                if response != protection.acceptance() {
                    return Err(invalid());
                }
                let digest = node
                    .upload_body(&mut channel, file.into_std().await, before, &view, &auth)
                    .await?;
                auth(&mut || Ok(()))?;
                channel.send(&digest).await.map_err(io::Error::other)?;
                if timeout(IDLE, channel.recv())
                    .await?
                    .map_err(io::Error::other)?
                    != SAVED
                {
                    return Err(invalid());
                }
                Ok::<_, io::Error>("sent")
            };
            let phase = tokio::select! {biased; _=cancel=>"cancelled",result=upload=>result.unwrap_or("failed")};
            node.direct_files
                .update(id, phase, (phase == "sent").then_some(size), true);
        };
        tokio::spawn(permit.track(task));
        Ok(id)
    }

    fn check_direct(&self, c: &Channel, account: &str) -> io::Result<()> {
        let proof = c.peer_announcement();
        if self.runtime_work.is_closed()
            || !c.io_admitted()
            || !self.direct_identity_allowed(c.peer_identity(), account)
            || proof.is_some_and(|p| p.post_office)
            || proof.and_then(|p| p.account_id()).as_deref() != Some(account)
            || !self.account_allowed(c.peer_identity(), proof)
            || !self.personal_peer_allowed(c.peer_identity(), proof)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    pub(super) async fn receive_direct_file(&self, mut channel: Channel, request: &[u8]) {
        let Some(proof) = channel.peer_announcement() else {
            return;
        };
        let Some(account) = proof.account_id() else {
            return;
        };
        if self.check_direct(&channel, &account).is_err() || request.len() < 10 {
            return;
        }
        let Some((protection, checksum)) = Protection::parse(request[0]) else {
            return;
        };
        let size = u64::from_be_bytes(request[1..9].try_into().unwrap());
        let Ok(name) = std::str::from_utf8(&request[9..]) else {
            return;
        };
        if validate(name, size).is_err() {
            return;
        }
        let id = Uuid::new_v4();
        let view = Transfer {
            id,
            device: channel.peer_identity().user_id(),
            account,
            peer: proof.name.clone(),
            incoming: true,
            name: name.to_owned(),
            size,
            protection,
            checksum,
            done: 0,
            phase: "offer",
        };
        let (answer, rx) = oneshot::channel();
        let Ok(cancel) = self.direct_files.register(view.clone(), Some(answer)) else {
            return;
        };
        let download = async {
            let choice = tokio::select! {
                result=timeout(DECISION,rx)=>result?.map_err(io::Error::other)?,
                _=channel.watch_disconnect()=>return Err(invalid()),
            };
            let Some((destination, auth)) = choice else {
                channel.send(b"decline").await.map_err(io::Error::other)?;
                return Ok("declined");
            };
            self.check_direct(&channel, &view.account)?;
            self.download_body(&mut channel, destination, &view, &auth)
                .await?;
            let _ = timeout(IDLE, channel.send(SAVED)).await;
            Ok::<_, io::Error>("saved")
        };
        let phase = tokio::select! {biased; _=cancel=>"cancelled",result=download=>result.unwrap_or("failed")};
        self.direct_files
            .update(id, phase, (phase == "saved").then_some(size), true);
    }
}
