//! Explicit peer discovery for the current foreground participant.
use super::{DEFAULT_DISCOVERY_PORT, MobileError, MobileSession, PhoneIdentity, Result};
use std::net::{IpAddr, SocketAddr};

fn device_address(value: &str) -> Result<SocketAddr> {
    let value = value.trim();
    let address = value
        .parse::<SocketAddr>()
        .or_else(|_| {
            value
                .parse::<IpAddr>()
                .map(|ip| SocketAddr::new(ip, DEFAULT_DISCOVERY_PORT))
        })
        .map_err(|_| MobileError::InvalidInput)?;
    let ip = address.ip().to_canonical();
    if address.port() == 0
        || ip.is_unspecified()
        || ip.is_multicast()
        || matches!(ip, IpAddr::V4(v4) if v4.is_broadcast())
        || matches!(address, SocketAddr::V6(v6) if v6.scope_id() != 0)
    {
        return Err(MobileError::InvalidInput);
    }
    Ok(SocketAddr::new(ip, address.port()))
}

#[uniffi::export]
impl MobileSession {
    /// Applies only to this network session. A disconnect reopens with
    /// physical LAN discovery as the default, even for the same account.
    pub fn set_routed_discovery(&self, enabled: bool) -> Result<PhoneIdentity> {
        self.access(|s, runtime| {
            s.lan.as_ref().ok_or(MobileError::Network)?;
            if !enabled {
                s.retire_conference();
                s.retire_ice();
                s.offices.call_issuers.clear();
                s.offices.call_signals = false;
                s.offices.conference_host = None;
                s.node.set_relay_calls_enabled(false);
            }
            runtime.block_on(s.node.set_physical_lan_only(!enabled));
            Ok(s.identity())
        })
    }

    /// A successful return confirms only that a signed-response query was
    /// sent. The normal roster owns verification, presence and expiry.
    pub fn find_device(&self, address: String) -> Result<()> {
        let address = device_address(&address)?;
        self.access(|s, runtime| {
            let participant = s.lan.as_ref().ok_or(MobileError::Network)?;
            runtime
                .block_on(participant.probe_endpoint(address))
                .map_err(|_| MobileError::Network)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_numeric_address_uses_the_normal_port_unless_specified() {
        for (input, expected) in [
            (" 192.168.1.4 ", "192.168.1.4:47474"),
            ("2001:db8::e", "[2001:db8::e]:47474"),
            ("[2001:db8::e]:4444", "[2001:db8::e]:4444"),
        ] {
            assert_eq!(device_address(input).unwrap().to_string(), expected);
        }
        for invalid in [
            "[::ffff:224.0.0.1]:123",
            "192.168.1.4:65536",
            "0.0.0.0",
            "a.local",
        ] {
            assert!(device_address(invalid).is_err());
        }
    }
}
