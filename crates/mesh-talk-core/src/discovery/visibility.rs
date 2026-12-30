//! Announcement disclosure control, separate from application admission.
use super::scope::{self, LanInterface};
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::net::UdpSocket;
use tokio::sync::RwLock;

const SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// Per-device preferences. Invisible mode and interface scope remain independent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiscoveryPreferences {
    pub discover_peers: bool,
    pub announce_device: bool,
}

impl Default for DiscoveryPreferences {
    fn default() -> Self {
        Self {
            discover_peers: true,
            announce_device: true,
        }
    }
}

enum SendKind {
    Announce,
    AutomaticQuery,
    ExplicitQuery,
}

/// A shared discovery-only control. Suppression does not block TCP, conceal
/// already advertised identities, or retract queued/transmitted datagrams.
pub struct DiscoveryVisibility {
    public: RwLock<bool>,
    preferences: std::sync::RwLock<DiscoveryPreferences>,
    physical_lan_only: AtomicBool,
    inventory: Arc<dyn Fn() -> Vec<LanInterface> + Send + Sync>,
    changes: tokio::sync::watch::Sender<u64>,
}

impl DiscoveryVisibility {
    /// Signed announcements include both proactive sends and replies.
    pub async fn is_public(&self) -> bool {
        *self.public.read().await && self.preferences().announce_device
    }
    pub fn new(public: bool) -> Self {
        Self::with_inventory(public, scope::inventory)
    }

    pub(crate) fn with_inventory(
        public: bool,
        inventory: impl Fn() -> Vec<LanInterface> + Send + Sync + 'static,
    ) -> Self {
        Self::configured(public, DiscoveryPreferences::default(), inventory)
    }

    pub(crate) fn configured(
        public: bool,
        preferences: DiscoveryPreferences,
        inventory: impl Fn() -> Vec<LanInterface> + Send + Sync + 'static,
    ) -> Self {
        Self {
            public: RwLock::new(public),
            preferences: std::sync::RwLock::new(preferences),
            physical_lan_only: AtomicBool::new(false),
            inventory: Arc::new(inventory),
            changes: tokio::sync::watch::channel(0).0,
        }
    }

    pub(crate) fn preferences(&self) -> DiscoveryPreferences {
        *self.preferences.read().expect("discovery preferences")
    }

    // Serialize roster admission with a live policy change. Never keep a
    // receive lease while sending the reply (a writer may be waiting).
    pub(crate) async fn receive<T>(&self, apply: impl FnOnce(bool) -> T) -> T {
        let _guard = self.public.read().await;
        apply(self.preferences().discover_peers)
    }

    pub fn physical_lan_only(&self) -> bool {
        self.physical_lan_only.load(Ordering::Acquire)
    }

    pub async fn set_physical_lan_only(&self, enabled: bool) {
        self.set_policy_if(enabled, None, |commit| commit())
            .await
            .unwrap();
    }

    pub(crate) async fn set_policy_if(
        &self,
        enabled: bool,
        preferences: Option<DiscoveryPreferences>,
        authorize: impl FnOnce(&mut dyn FnMut() -> io::Result<()>) -> io::Result<()>,
    ) -> io::Result<()> {
        let _send_guard = self.public.write().await;
        authorize(&mut || {
            let mut changed = self.physical_lan_only.swap(enabled, Ordering::AcqRel) != enabled;
            if let Some(next) = preferences {
                let mut current = self.preferences.write().expect("discovery preferences");
                changed |= *current != next;
                *current = next;
            }
            if changed {
                self.changes
                    .send_modify(|generation| *generation = generation.wrapping_add(1));
            }
            Ok(())
        })
    }

    pub(crate) fn initialize_physical_lan_only(&self, enabled: bool) -> io::Result<()> {
        let _guard = self
            .public
            .try_write()
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "discovery already active"))?;
        self.physical_lan_only.store(enabled, Ordering::Release);
        Ok(())
    }

    /// Own the visibility lease and its I/O together so a stalled UDP socket
    /// cannot postpone a privacy change indefinitely. Lock wait belongs to the
    /// caller's lifecycle, while the future is polled only after admission under
    /// the bounded deadline, and cancellation drops it before releasing the lease.
    pub(crate) async fn with_routed_send<T>(
        &self,
        send: impl Future<Output = io::Result<T>>,
    ) -> io::Result<Option<T>> {
        self.with_send(SendKind::AutomaticQuery, send).await
    }

    pub(crate) async fn with_explicit_query<T>(
        &self,
        send: impl Future<Output = io::Result<T>>,
    ) -> io::Result<Option<T>> {
        self.with_send(SendKind::ExplicitQuery, send).await
    }

    async fn with_send<T>(
        &self,
        kind: SendKind,
        send: impl Future<Output = io::Result<T>>,
    ) -> io::Result<Option<T>> {
        let public = self.public.read().await;
        let allowed = match kind {
            SendKind::Announce => self.preferences().announce_device,
            SendKind::AutomaticQuery => {
                !self.physical_lan_only() && self.preferences().discover_peers
            }
            SendKind::ExplicitQuery => !self.physical_lan_only(),
        };
        if !*public || !allowed {
            return Ok(None);
        }
        tokio::time::timeout(SEND_TIMEOUT, send)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "discovery send timed out"))?
            .map(Some)
    }

    pub async fn routed_allowed(&self) -> bool {
        *self.public.read().await && !self.physical_lan_only() && self.preferences().discover_peers
    }

    pub(crate) fn physical_ipv4_addrs(&self) -> Vec<std::net::Ipv4Addr> {
        (self.inventory)()
            .into_iter()
            .filter_map(|interface| match interface.address {
                std::net::IpAddr::V4(ip) => Some(ip),
                _ => None,
            })
            .collect()
    }

    /// Observed interface scope, not a claim about a peer's physical location.
    pub(crate) fn discovery_scope(&self) -> Vec<LanInterface> {
        (self.inventory)()
    }

    pub(crate) fn accepts_source(&self, source: SocketAddr) -> bool {
        !self.physical_lan_only() || scope::permits(&(self.inventory)(), source)
    }

    /// Wait for in-flight announcement sends before changing visibility. Once
    /// disabling returns, subsequent sends cannot start until enabled again;
    /// packets already handed to the OS may still arrive afterward.
    pub async fn set_public(&self, public: bool) {
        let mut current = self.public.write().await;
        if *current != public {
            *current = public;
            self.changes
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
    }

    pub(crate) fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Initialize only before discovery tasks start. A live send means the host
    /// violated startup ordering; fail rather than expose persisted private mode.
    pub(crate) fn initialize_public(&self, public: bool) -> io::Result<()> {
        let mut current = self
            .public
            .try_write()
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "discovery already active"))?;
        *current = public;
        Ok(())
    }

    pub(crate) async fn send_announce(
        &self,
        socket: &UdpSocket,
        bytes: &[u8],
        target: SocketAddr,
    ) -> io::Result<bool> {
        self.with_send(
            SendKind::Announce,
            self.send_announce_inner(socket, bytes, target),
        )
        .await
        .map(|sent| sent.unwrap_or(false))
    }

    async fn send_announce_inner(
        &self,
        socket: &UdpSocket,
        bytes: &[u8],
        target: SocketAddr,
    ) -> io::Result<bool> {
        if self.physical_lan_only() {
            if target.ip() == std::net::IpAddr::V4(crate::transport::net::DISCOVERY_MULTICAST_GROUP)
            {
                // Never let the default route select an overlay for a scoped
                // announce. Each physical IPv4 source gets its own LAN socket.
                for interface in (self.inventory)() {
                    if let std::net::IpAddr::V4(source) = interface.address {
                        let sender = UdpSocket::bind((source, 0)).await?;
                        socket2::SockRef::from(&sender).set_multicast_if_v4(&source)?;
                        sender.set_multicast_ttl_v4(1)?;
                        sender.send_to(bytes, target).await?;
                    }
                }
                return Ok(true);
            }
            if !self.accepts_source(target) {
                return Ok(false);
            }
        }
        #[cfg(windows)]
        if target.ip() == std::net::IpAddr::V4(crate::transport::net::DISCOVERY_MULTICAST_GROUP) {
            crate::transport::net::send_discovery_multicast(bytes, target).await?;
            return Ok(true);
        }
        socket.send_to(bytes, target).await?;
        Ok(true)
    }
}

impl Default for DiscoveryVisibility {
    fn default() -> Self {
        Self::new(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn visibility_lock_wait_does_not_consume_the_send_deadline() {
        let visibility = Arc::new(DiscoveryVisibility::default());
        // The writer holds the visibility guard while the send queues. Lock
        // wait belongs to the caller, so it must not spend the send deadline.
        let policy = visibility.public.write().await;
        let sender_visibility = Arc::clone(&visibility);
        let send = tokio::spawn(async move {
            sender_visibility
                .with_routed_send(std::future::pending::<io::Result<()>>())
                .await
        });
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        assert!(
            !send.is_finished(),
            "the send must wait for the existing policy writer"
        );
        drop(policy);
        assert!(
            matches!(send.await.unwrap(), Err(error) if error.kind() == io::ErrorKind::TimedOut),
            "the send deadline must begin only after admission"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn liveness_stalled_routed_send_releases_visibility_before_policy_change() {
        let visibility = DiscoveryVisibility::default();
        // A pending operation represents an OS socket that never becomes writable.
        // It is polled only after the real visibility owner grants disclosure.
        let send = visibility.with_routed_send(std::future::pending::<io::Result<()>>());
        tokio::pin!(send);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut send)
                .await
                .is_err()
        );
        assert!(visibility.public.try_write().is_err());
        let disable = visibility.set_public(false);
        tokio::pin!(disable);
        let (sent, ()) = tokio::join!(&mut send, &mut disable);
        assert!(matches!(sent, Err(error) if error.kind() == io::ErrorKind::TimedOut));
        assert!(!visibility.is_public().await);
        assert_eq!(
            visibility
                .with_routed_send(async { panic!("private discovery polled a send") })
                .await
                .unwrap(),
            None::<()>
        );
    }

    #[tokio::test]
    async fn physical_scope_does_not_override_invisibility_or_an_active_send() {
        let visibility = DiscoveryVisibility::default();
        let send = visibility.public.read().await;
        let change = visibility.set_physical_lan_only(true);
        tokio::pin!(change);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(30), &mut change)
                .await
                .is_err()
        );
        drop(send);
        change.await;
        assert!(!visibility.routed_allowed().await);
        visibility.set_public(false).await;
        visibility.set_physical_lan_only(false).await;
        assert!(
            !visibility.routed_allowed().await,
            "scope changes must preserve invisibility"
        );
    }

    #[tokio::test]
    async fn physical_scope_is_initialized_before_first_send_and_changes_live() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let visibility = DiscoveryVisibility::with_inventory(true, || {
            vec![super::super::scope::LanInterface {
                address: "192.168.1.2".parse().unwrap(),
                prefix: 24,
                index: Some(1),
            }]
        });
        visibility.initialize_physical_lan_only(true).unwrap();
        assert!(
            !visibility
                .send_announce(&sender, b"identity", receiver.local_addr().unwrap())
                .await
                .unwrap()
        );
        visibility.set_physical_lan_only(false).await;
        assert!(
            visibility
                .send_announce(&sender, b"public", receiver.local_addr().unwrap())
                .await
                .unwrap()
        );
        let mut buf = [0; 128];
        receiver.recv_from(&mut buf).await.unwrap();
        visibility.set_physical_lan_only(true).await;
        assert!(
            !visibility
                .send_announce(&sender, b"identity", receiver.local_addr().unwrap())
                .await
                .unwrap()
        );
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(100),
                receiver.recv_from(&mut buf)
            )
            .await
            .is_err()
        );
        assert!(!visibility.routed_allowed().await);
    }

    #[tokio::test]
    async fn private_discovery_never_sends_an_announce() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let visibility = DiscoveryVisibility::new(false);
        visibility
            .send_announce(&sender, b"identity", receiver.local_addr().unwrap())
            .await
            .unwrap();
        let mut buf = [0; 128];
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(100),
                receiver.recv_from(&mut buf)
            )
            .await
            .is_err(),
            "private discovery disclosed an announcement"
        );
    }

    #[tokio::test]
    async fn disabling_waits_for_active_send_guards_then_blocks_future_sends() {
        let visibility = DiscoveryVisibility::default();
        let in_flight_send = visibility.public.read().await;
        let stalled = visibility.with_routed_send(std::future::pending::<io::Result<()>>());
        tokio::pin!(stalled);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut stalled)
                .await
                .is_err()
        );
        drop(in_flight_send);
        let disable = visibility.set_public(false);
        tokio::pin!(disable);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut disable)
                .await
                .is_err(),
            "disable must wait for the active send and its I/O guard"
        );
        let (sent, ()) = tokio::join!(&mut stalled, &mut disable);
        assert!(matches!(sent, Err(error) if error.kind() == io::ErrorKind::TimedOut));
        assert!(!visibility.is_public().await);
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        assert!(
            !visibility
                .send_announce(&sender, b"identity", receiver.local_addr().unwrap())
                .await
                .unwrap()
        );
        let mut buf = [0; 128];
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(100),
                receiver.recv_from(&mut buf)
            )
            .await
            .is_err()
        );
    }
}
