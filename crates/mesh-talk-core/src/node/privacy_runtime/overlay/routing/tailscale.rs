//! Owns a single running child. Only this adapter depends on the Rust tsnet
//! host. The outbound command owner survives cancellation of individual sends.
use super::{Arc, Binding, Bindings, Node, PublicIdentity, TcpStream, Weak, io, oneshot, watch};
use crate::discovery::Announce;
pub use mesh_talk_tailscale::{Node as EmbeddedNode, PathProbe, Status};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::{
    sync::mpsc,
    task::{JoinHandle, JoinSet},
};

// In-process generation for the existing delivery scheduler. No tailnet
// identifier enters its endpoint sets or diagnostic records.
static NEXT_BINDING: AtomicU64 = AtomicU64::new(1);

enum Command {
    Dial(String, oneshot::Sender<io::Result<TcpStream>>),
    Probe(String, oneshot::Sender<io::Result<PathProbe>>),
    Status(oneshot::Sender<io::Result<Status>>),
    Stop(bool),
}

/// Session-scoped authorizations. No mapping is inferred from host names,
/// IPs, or another enrollment. Dropping this handle disables all routes.
pub struct TailscaleManager {
    node: Weak<Node>,
    bindings: Arc<Bindings>,
    local: String,
    scope: String,
    commands: mpsc::Sender<Command>,
    task: Option<JoinHandle<io::Result<()>>>,
}

fn offline() -> io::Error {
    io::ErrorKind::NotConnected.into()
}

/// Native persistence stores a reference, never an alternate source of identity proofs.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TailscalePin {
    pub peer: String,
    pub device: String,
    pub fingerprint: String,
}

impl TailscalePin {
    pub fn new(peer: &str, proof: &Announce) -> Option<Self> {
        use sha2::{Digest, Sha256};
        if peer.is_empty() || proof.post_office || !proof.valid_presence() {
            return None;
        }
        let fingerprint = Sha256::new()
            .chain_update(proof.ed25519_pub)
            .chain_update(proof.x25519_pub)
            .chain_update(proof.account_id()?)
            .finalize();
        Some(Self {
            peer: peer.to_owned(),
            device: proof.public().user_id(),
            fingerprint: hex::encode(fingerprint),
        })
    }
}

impl Node {
    /// Candidates for explicit selection. Do not infer a match by display name.
    pub fn tailscale_contacts(&self) -> Vec<Announce> {
        self.historical_peer_proofs()
            .into_iter()
            .filter(|p| {
                !p.post_office && p.public() != self.identity.public() && p.account_cert.is_some()
            })
            .collect()
    }

    pub fn tailscale_pin(&self, peer: &str, device: &str) -> Option<TailscalePin> {
        let proof = self.historical_identity_proof(device)?;
        if proof.public() == self.identity.public() {
            return None;
        }
        TailscalePin::new(peer, &proof)
    }

    /// Attach an independently enrolled helper to this profile. Requires a
    /// configured account presence and one explicit host owner per profile.
    pub async fn attach_tailscale(
        self: &Arc<Self>,
        mut network: EmbeddedNode,
    ) -> io::Result<TailscaleManager> {
        let status = network.status().await?;
        if self.own_presence().is_none()
            || status.state != "Running"
            || status.id.is_empty()
            || status.scope.is_empty()
        {
            return Err(offline());
        }
        let mut incoming = network.watch_mesh().await?;
        let bindings = Arc::new(Bindings::default());
        {
            let mut slot = self.privacy.overlay.0.lock().expect("overlay");
            if slot.upgrade().is_some() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            *slot = Arc::downgrade(&bindings);
        }
        let (commands, mut queue) = mpsc::channel(8);
        let owner = Arc::downgrade(self);
        let table = Arc::downgrade(&bindings);
        let local = status.id.clone();
        let scope = status.scope.clone();
        let task = tokio::spawn(async move {
            let mut sessions = JoinSet::new();
            // Keep the read future alive across commands. A partial
            // notification must never become the next frame.
            let receive = async {
                loop {
                    let (peer, stream) = incoming.accept().await?;
                    let Some(table) = table.upgrade() else {
                        return Err::<bool, _>(offline());
                    };
                    let grant = table
                        .0
                        .lock()
                        .expect("bindings")
                        .iter()
                        .find(|b| b.peer == peer)
                        .map(|b| (b.device.clone(), b.lifetime.subscribe()));
                    let Some((expected, mut revoked)) = grant else {
                        continue;
                    };
                    while sessions.try_join_next().is_some() {}
                    if sessions.len() >= 7 {
                        continue;
                    }
                    let Some(node) = owner.upgrade() else {
                        return Err(offline());
                    };
                    sessions.spawn(async move {
                        tokio::select! {
                            biased;
                            _=revoked.changed()=>{},
                            _=node.serve_overlay(stream,&expected)=>{},
                        }
                    });
                }
            };
            let control = async {
                while let Some(command) = queue.recv().await {
                    match command {
                        Command::Status(reply) => {
                            let _ = reply.send(network.status().await);
                        }
                        Command::Probe(peer, reply) => {
                            if !reply.is_closed() {
                                let _ = reply.send(network.probe_path(&peer).await);
                            }
                        }
                        Command::Dial(peer, reply) => {
                            if reply.is_closed() {
                                continue;
                            }
                            let result = match network.status().await {
                                Ok(st)
                                    if st.state == "Running"
                                        && st.id == local
                                        && st.scope == scope
                                        && st.peers.iter().any(|p| p.id == peer) =>
                                {
                                    network.dial_mesh(&peer).await
                                }
                                // An enrollment or target mismatch cannot be
                                // retried as an interrupted TCP connection.
                                Ok(st) if st.id != local || st.scope != scope => {
                                    Err(io::ErrorKind::PermissionDenied.into())
                                }
                                Ok(st) if st.state == "Running" => {
                                    Err(io::ErrorKind::NotFound.into())
                                }
                                _ => Err(offline()),
                            };
                            let _ = reply.send(result);
                        }
                        Command::Stop(logout) => return Ok(logout),
                    }
                }
                Ok(false)
            };
            // Stop reading notifications before closing the helper. EOF on
            // the watch must never race a successful logout acknowledgement.
            let result = tokio::select! {result=receive=>result, result=control=>result};
            if let Some(table) = table.upgrade() {
                table.0.lock().expect("bindings").clear();
                if let Some(node) = owner.upgrade() {
                    node.delivery_notify.notify_one();
                }
            }
            sessions.shutdown().await;
            if result? {
                network.logout().await
            } else {
                network.stop().await
            }
        });
        Ok(TailscaleManager {
            node: Arc::downgrade(self),
            bindings,
            local: status.id,
            scope: status.scope,
            commands,
            task: Some(task),
        })
    }
}

impl TailscaleManager {
    /// Watch EOF, child failure or loss of the control worker without issuing
    /// traffic. Only the profile owner can decide whether to re-enroll a route.
    pub async fn closed(&self) {
        self.commands.closed().await;
    }

    /// Fetch the current, bounded directory. Missing nodes lose their
    /// authorizations. A truncated response is deliberately fail closed.
    pub async fn refresh(&mut self) -> io::Result<Status> {
        let (reply, rx) = oneshot::channel();
        self.commands
            .send(Command::Status(reply))
            .await
            .map_err(|_| offline())?;
        let status = rx.await.map_err(|_| offline())??;
        let mut entries = self.bindings.0.lock().expect("bindings");
        let current =
            status.state == "Running" && status.id == self.local && status.scope == self.scope;
        let count = entries.len();
        entries.retain(|b| current && status.peers.iter().any(|p| p.id == b.peer));
        if count != entries.len()
            && let Some(node) = self.node.upgrade()
        {
            node.delivery_notify.notify_one();
        }
        if current { Ok(status) } else { Err(offline()) }
    }

    pub fn bindings(&self) -> Vec<(String, PublicIdentity)> {
        self.bindings
            .0
            .lock()
            .expect("bindings")
            .iter()
            .map(|b| (b.peer.clone(), b.device.clone()))
            .collect()
    }

    /// Probe only an active, exact device binding. The helper resolves the
    /// stable peer in this session, never through the system routing table.
    pub async fn probe_path(&mut self, peer: &str, device: &str) -> io::Result<PathProbe> {
        self.refresh().await?;
        let mut revoked = self
            .bindings
            .0
            .lock()
            .expect("bindings")
            .iter()
            .find(|b| b.peer == peer && b.device.user_id() == device)
            .ok_or(io::ErrorKind::PermissionDenied)?
            .lifetime
            .subscribe();
        let (tx, rx) = oneshot::channel();
        self.commands
            .try_send(Command::Probe(peer.to_owned(), tx))
            .map_err(|_| offline())?;
        tokio::select! {
            biased;
            _ = revoked.changed() => Err(offline()),
            result = rx => result.map_err(|_| offline())?,
        }
    }

    /// The caller must independently trust this signed Mesh Talk contact.
    /// Node names and Tailscale membership never grant messaging permission.
    pub async fn bind(&mut self, peer: &str, proof: &Announce) -> io::Result<()> {
        let node = self.node.upgrade().ok_or_else(offline)?;
        let status = self.refresh().await?;
        let _guard = node.privacy.gate.read().await;
        self.authorize(&node, &status, peer, proof, true)
    }

    /// Reconcile one bounded directory snapshot against previously approved pins.
    /// A missing proof or a changed enrollment must revoke even a live grant.
    pub async fn restore(&mut self, scope: &str, pins: &[TailscalePin]) -> io::Result<Status> {
        let status = self.refresh().await?;
        let node = self.node.upgrade().ok_or_else(offline)?;
        let _guard = node.privacy.gate.read().await;
        let mut approved = Vec::new();
        if scope == status.scope && pins.len() <= 256 {
            for pin in pins {
                if let Some(proof) = node.historical_identity_proof(&pin.device)
                    && TailscalePin::new(&pin.peer, &proof).as_ref() == Some(pin)
                    && status.peers.iter().any(|p| p.id == pin.peer)
                {
                    approved.push((pin, proof));
                }
            }
        }
        for (peer, device) in self.bindings() {
            if !approved
                .iter()
                .any(|(p, proof)| p.peer == peer && proof.public() == device)
            {
                self.unbind(&peer);
            }
        }
        for (pin, proof) in approved {
            self.authorize(&node, &status, &pin.peer, &proof, false)?;
        }
        Ok(status)
    }

    fn authorize(
        &self,
        node: &Node,
        status: &Status,
        peer: &str,
        proof: &Announce,
        remember: bool,
    ) -> io::Result<()> {
        let device = proof.public();
        let account = proof.account_id().ok_or(io::ErrorKind::InvalidInput)?;
        if device == node.identity.public() || proof.post_office || !proof.valid_presence() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if peer == self.local || !status.peers.iter().any(|p| p.id == peer) {
            return Err(io::ErrorKind::NotFound.into());
        }
        {
            let entries = self.bindings.0.lock().expect("bindings");
            if let Some(prev) = entries
                .iter()
                .find(|b| b.peer == peer || b.device.user_id() == device.user_id())
            {
                return if prev.peer == peer && prev.device == device && prev.account == account {
                    Ok(())
                } else {
                    Err(io::ErrorKind::AlreadyExists.into())
                };
            }
        }
        if remember {
            node.remember_authenticated_peer(&device, Some(proof), None)
                .map_err(|_| io::ErrorKind::PermissionDenied)?;
        }
        let id = peer.to_owned();
        let tx = self.commands.clone();
        let dial = Arc::new(move || {
            let (reply, rx) = oneshot::channel();
            tx.try_send(Command::Dial(id.clone(), reply))
                .map_err(|err| match err {
                    mpsc::error::TrySendError::Closed(_) => offline(),
                    mpsc::error::TrySendError::Full(_) => io::ErrorKind::WouldBlock.into(),
                })?;
            Ok(rx)
        });
        let mut entries = self.bindings.0.lock().expect("bindings");
        if self.commands.is_closed() {
            return Err(offline());
        }
        let revision = NEXT_BINDING.fetch_add(1, Ordering::Relaxed);
        entries.push(Binding {
            revision,
            peer: peer.to_owned(),
            device: device.clone(),
            account,
            dial,
            lifetime: watch::channel(()).0,
        });
        drop(entries);
        // Only a newly authorized route can wake previously parked replies.
        // Refreshes of the same pin return above, before touching delivery work.
        node.delivery
            .lock()
            .expect("delivery lock")
            .queue_overlay_repair(&device, crate::node::node::now_millis(), revision);
        node.delivery_notify.notify_one();
        Ok(())
    }

    pub fn unbind(&mut self, peer: &str) -> bool {
        let mut entries = self.bindings.0.lock().expect("bindings");
        let n = entries.len();
        entries.retain(|b| b.peer != peer);
        let removed = entries.len() != n;
        if removed && let Some(node) = self.node.upgrade() {
            node.delivery_notify.notify_one();
        }
        removed
    }

    async fn finish(mut self, logout: bool) -> io::Result<()> {
        self.bindings.0.lock().expect("bindings").clear();
        self.commands
            .send(Command::Stop(logout))
            .await
            .map_err(|_| offline())?;
        let task = self.task.as_mut().ok_or_else(offline)?;
        let result = task.await.map_err(io::Error::other)?;
        self.task.take();
        result
    }
    pub async fn stop(self) -> io::Result<()> {
        self.finish(false).await
    }
    pub async fn logout(self) -> io::Result<()> {
        self.finish(true).await
    }
}

impl Drop for TailscaleManager {
    fn drop(&mut self) {
        self.bindings.0.lock().expect("bindings").clear();
        if let Some(task) = self.task.take() {
            if let Some(node) = self.node.upgrade() {
                node.delivery_notify.notify_one();
            }
            task.abort()
        }
    }
}
