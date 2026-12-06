//! Ephemeral conference allocations on the existing authenticated office listener.
//! The control connection owns its UDP allocation and all subscriber capabilities.
use crate::voice_fanout::{Capability, FanoutRelay};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io,
    net::{IpAddr, SocketAddr},
    path::Path,
    time::Duration,
};
use tokio::sync::Semaphore;

pub(crate) const PREFIX: &[u8] = b"MTCF1";
pub(crate) const PROBE: &[u8] = b"MTCF1?";
pub(crate) const AVAILABLE: &[u8] = b"MTCF1+";
pub(crate) const DENIED: &[u8] = b"MTCF1-";
pub(crate) const MAX_LISTENERS: usize = 16;
pub(crate) const LEASE: Duration = Duration::from_secs(1800);

#[derive(Deserialize, Serialize)]
pub(crate) struct Request {
    pub listeners: usize,
    pub upstream: Option<(SocketAddr, [u8; 32])>,
}
#[derive(Deserialize, Serialize)]
pub(crate) struct Allocation {
    pub addr: SocketAddr,
    pub publisher: [u8; 32],
    pub listeners: Vec<[u8; 32]>,
}

pub(crate) async fn allocate(
    bind: IpAddr,
    request: Request,
) -> io::Result<(FanoutRelay, Allocation)> {
    if !(1..=MAX_LISTENERS).contains(&request.listeners) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let relay = FanoutRelay::bind(SocketAddr::new(bind, 0), LEASE).await?;
    if let Some((addr, key)) = request.upstream {
        let key = Capability(key);
        relay.attach_upstream(addr, key).await?;
    }
    let allocation = Allocation {
        addr: relay.local_addr(),
        publisher: relay.publisher().0,
        listeners: (0..request.listeners)
            .map(|_| relay.subscribe().map(|key| key.0))
            .collect::<io::Result<_>>()?,
    };
    Ok((relay, allocation))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    bind_ip: IpAddr,
    #[serde(default)]
    advertise_ip: Option<IpAddr>,
    allowed_devices: HashSet<String>,
    #[serde(default)]
    upstream_ips: HashSet<IpAddr>,
}

pub(crate) fn unicast(ip: IpAddr) -> bool {
    !ip.is_unspecified() && !ip.is_multicast() && ip != std::net::Ipv4Addr::BROADCAST
}

pub(crate) struct Service {
    config: Config,
    permits: Semaphore,
}
impl Service {
    pub fn load(path: &Path) -> io::Result<Self> {
        use std::io::Read;
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let file = options.open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut bytes = Vec::new();
        file.take(65537).read_to_end(&mut bytes)?;
        if bytes.len() > 65536 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let config: Config = serde_json::from_slice(&bytes)?;
        if !unicast(config.bind_ip)
            || config
                .advertise_ip
                .is_some_and(|ip| !unicast(ip) || ip.is_ipv4() != config.bind_ip.is_ipv4())
            || !(1..=1024).contains(&config.allowed_devices.len())
            || config.allowed_devices.iter().any(|id| {
                id.len() != 32
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
            || config.upstream_ips.len() > 64
            || config.upstream_ips.iter().any(|ip| !unicast(*ip))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            config,
            permits: Semaphore::new(32),
        })
    }
    pub fn enrolled(&self, device: &str) -> bool {
        self.config.allowed_devices.contains(device)
    }

    pub async fn serve<IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send>(
        &self,
        frame: &[u8],
        channel: &mut crate::transport::SecureChannel<IO>,
    ) -> Result<(), super::federation::IndexedRelayError> {
        if !self.enrolled(&channel.peer_identity().user_id()) {
            channel.send(DENIED).await?;
            return Ok(());
        }
        if frame == PROBE {
            channel.send(AVAILABLE).await?;
            return Ok(());
        }
        let request = frame
            .strip_prefix(PREFIX)
            .filter(|body| body.len() <= 1024)
            .and_then(|body| serde_json::from_slice::<Request>(body).ok())
            .filter(|r| {
                r.upstream.is_none_or(|(addr, _)| {
                    addr.port() != 0 && self.config.upstream_ips.contains(&addr.ip())
                })
            });
        let (Some(request), Ok(_permit)) = (request, self.permits.try_acquire()) else {
            channel.send(DENIED).await?;
            return Ok(());
        };
        let (relay, mut allocation) = allocate(self.config.bind_ip, request).await?;
        if let Some(ip) = self.config.advertise_ip {
            allocation.addr.set_ip(ip)
        }
        channel
            .send(&serde_json::to_vec(&allocation).expect("allocation serializes"))
            .await?;
        let _ = tokio::time::timeout(LEASE, channel.recv()).await;
        relay.shutdown().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn conference_allocation_verifies_an_ipv6_upstream_from_an_ipv4_site() {
        let (source, root) = allocate(
            std::net::Ipv6Addr::LOCALHOST.into(),
            Request {
                listeners: 1,
                upstream: None,
            },
        )
        .await
        .unwrap();
        let (site, downstream) = allocate(
            std::net::Ipv4Addr::LOCALHOST.into(),
            Request {
                listeners: 1,
                upstream: Some((root.addr, root.listeners[0])),
            },
        )
        .await
        .unwrap();
        assert!(downstream.addr.is_ipv4());
        site.shutdown().await;
        source.shutdown().await;
    }
}
