//! A member relay advertises the local interface used to reach each device.
//! Route discovery happens once per allocation. Signed tickets retain one port.
use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub(super) struct MemberRoutes {
    addresses: BTreeMap<String, IpAddr>,
    default: IpAddr,
}

impl MemberRoutes {
    pub(super) fn new(addresses: BTreeMap<String, IpAddr>) -> Result<Self, NodeError> {
        let default = *addresses.values().next().ok_or_else(unavailable)?;
        Ok(Self { addresses, default })
    }

    pub(super) fn bind_ip(&self) -> IpAddr {
        if self.addresses.values().all(|ip| *ip == self.default) {
            self.default
        } else if self.addresses.values().all(IpAddr::is_ipv4) {
            Ipv4Addr::UNSPECIFIED.into()
        } else {
            Ipv6Addr::UNSPECIFIED.into()
        }
    }

    pub(super) fn address(&self, device: &str, port: u16) -> SocketAddr {
        SocketAddr::new(*self.addresses.get(device).unwrap_or(&self.default), port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conference_member_routes_keep_single_interface_and_sign_distinct_ipv4_locators() {
        let lan = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 2));
        let overlay = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 2));
        let routes = MemberRoutes::new(BTreeMap::from([("device-a".into(), lan)])).unwrap();
        assert_eq!(routes.bind_ip(), lan);
        let routes = MemberRoutes::new(BTreeMap::from([
            ("device-a".into(), lan),
            ("device-b".into(), overlay),
        ]))
        .unwrap();
        assert_eq!(routes.bind_ip(), IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert_eq!(routes.address("device-a", 5000), SocketAddr::new(lan, 5000));
        assert_eq!(
            routes.address("device-b", 5000),
            SocketAddr::new(overlay, 5000)
        );
        assert!(!routes.address("unrouted", 5000).ip().is_unspecified());
    }

    #[tokio::test]
    async fn conference_member_routes_share_one_port_and_authenticate_each_recipient() {
        let routes = MemberRoutes::new(BTreeMap::from([
            ("lan".into(), IpAddr::V4(Ipv4Addr::LOCALHOST)),
            ("overlay".into(), IpAddr::V6(Ipv6Addr::LOCALHOST)),
        ]))
        .unwrap();
        let (relay, grants) = office::allocate(
            routes.bind_ip(),
            office::Request {
                listeners: 1,
                upstream: None,
            },
        )
        .await
        .unwrap();
        let port = grants.addr.port();
        let publisher = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let listener = UdpSocket::bind("[::1]:0").await.unwrap();
        publisher
            .connect(routes.address("lan", port))
            .await
            .unwrap();
        listener
            .connect(routes.address("overlay", port))
            .await
            .unwrap();
        let publishing = Capability(grants.publisher);
        let receiving = Capability(grants.listeners[0]);
        voice_fanout::verify_endpoint(&publisher, &publishing)
            .await
            .unwrap();
        voice_fanout::bind_subscriber(&listener, &receiving)
            .await
            .unwrap();
        publisher
            .send(&voice_fanout::publish_packet(&publishing, 7, b"voice").unwrap())
            .await
            .unwrap();
        let mut buffer = [0; 128];
        let n = timeout(Duration::from_secs(2), listener.recv(&mut buffer))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            voice_fanout::receive_packet(&receiving, &buffer[..n]),
            Some((7, b"voice".as_slice()))
        );
        relay.shutdown().await;
    }
}
